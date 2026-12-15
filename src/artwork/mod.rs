//! Lean bounded LRU cover-art texture cache (~0.9 MB GPU VRAM ceiling).

use std::collections::{HashMap, HashSet};
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crossbeam_channel::{Receiver, Sender};
use egui::{Color32, ColorImage, Context, TextureHandle, TextureOptions};
use image::imageops::FilterType;
use tokio::sync::Semaphore;

use crate::api::catalog::compact_artwork_url;

pub const ARTWORK_LRU_CAPACITY: usize = 24;
const THUMB_SIZE_PX: u32 = 96;
const HERO_SIZE_PX: u32 = 256;
const MAX_CONCURRENT_DOWNLOADS: usize = 3;
const MAX_FAILED_CACHE: usize = 96;
const MAX_ACCENT_CACHE: usize = 64;

struct LoadedArtwork {
    url: String,
    is_hero: bool,
    image: Option<ColorImage>,
    accent: Option<Color32>,
}

pub struct ArtworkCache {
    textures: lru::LruCache<String, TextureHandle>,
    accents: HashMap<String, Color32>,
    hero: Option<(String, TextureHandle)>,
    hero_inflight: Option<String>,
    inflight: HashSet<String>,
    failed: HashSet<String>,
    tx: Sender<LoadedArtwork>,
    rx: Receiver<LoadedArtwork>,
    http: reqwest::Client,
    sem: Arc<Semaphore>,
    rt: tokio::runtime::Handle,
    window_hidden: Arc<AtomicBool>,
}

impl ArtworkCache {
    pub fn new(
        rt: tokio::runtime::Handle,
        shared_http: reqwest::Client,
        window_hidden: Arc<AtomicBool>,
    ) -> Self {
        let (tx, rx) = crossbeam_channel::unbounded();
        Self {
            textures: lru::LruCache::new(NonZeroUsize::new(ARTWORK_LRU_CAPACITY).unwrap()),
            accents: HashMap::new(),
            hero: None,
            hero_inflight: None,
            inflight: HashSet::new(),
            failed: HashSet::new(),
            tx,
            rx,
            http: shared_http,
            sem: Arc::new(Semaphore::new(MAX_CONCURRENT_DOWNLOADS)),
            rt,
            window_hidden,
        }
    }

    pub fn release_gpu_textures(&mut self) {
        self.textures.clear();
        self.hero = None;
        self.hero_inflight = None;
        self.inflight.clear();
    }

    pub fn drain_ready(&mut self, ctx: &Context) {
        while let Ok(item) = self.rx.try_recv() {
            if item.is_hero {
                if self.hero_inflight.as_deref() == Some(item.url.as_str()) {
                    self.hero_inflight = None;
                }
                if let Some(color_img) = item.image {
                    let handle = ctx.load_texture(
                        format!("hero:{}", item.url),
                        color_img,
                        TextureOptions::LINEAR,
                    );
                    self.hero = Some((item.url.clone(), handle));
                }
                if let Some(acc) = item.accent {
                    self.store_accent(&item.url, acc);
                }
                continue;
            }

            self.inflight.remove(&item.url);
            if let Some(color_img) = item.image {
                let handle = ctx.load_texture(&item.url, color_img, TextureOptions::LINEAR);
                let _ = self.textures.push(item.url.clone(), handle);
                if let Some(acc) = item.accent {
                    self.store_accent(&item.url, acc);
                }
            } else {
                if self.failed.len() >= MAX_FAILED_CACHE {
                    self.failed.clear();
                }
                self.failed.insert(item.url);
            }
        }
    }

    fn store_accent(&mut self, url: &str, color: Color32) {
        if self.accents.len() >= MAX_ACCENT_CACHE {
            self.accents.clear();
        }
        self.accents.insert(url.to_string(), color);
    }

    pub fn accent_for(&self, raw_url: Option<&str>) -> Option<Color32> {
        let raw = raw_url?;
        if let Some(compact) = compact_artwork_url(Some(raw)) {
            if let Some(&c) = self.accents.get(&compact) {
                return Some(c);
            }
        }
        let hero = hero_artwork_url(raw);
        self.accents.get(&hero).copied()
    }

    pub fn get_or_request(&mut self, ctx: &Context, raw_url: &str) -> Option<&TextureHandle> {
        let url = compact_artwork_url(Some(raw_url))?;
        if self.textures.contains(&url) {
            return self.textures.get(&url);
        }
        if self.failed.contains(&url) || self.inflight.contains(&url) {
            return None;
        }
        self.inflight.insert(url.clone());
        self.spawn_fetch(ctx.clone(), url, THUMB_SIZE_PX, false);
        None
    }

    #[allow(dead_code)]
    pub fn get_or_request_hero(&mut self, ctx: &Context, raw_url: &str) -> Option<&TextureHandle> {
        let hero_url = hero_artwork_url(raw_url);
        if self.hero.as_ref().is_some_and(|(u, _)| u == &hero_url) {
            return self.hero.as_ref().map(|(_, h)| h);
        }
        if self.hero_inflight.as_deref() != Some(hero_url.as_str())
            && !self.failed.contains(&hero_url)
        {
            self.hero_inflight = Some(hero_url.clone());
            self.spawn_fetch(ctx.clone(), hero_url, HERO_SIZE_PX, true);
        }
        self.get_or_request(ctx, raw_url)
    }

    fn spawn_fetch(&self, ctx: Context, url: String, size_px: u32, is_hero: bool) {
        let tx = self.tx.clone();
        let http = self.http.clone();
        let sem = self.sem.clone();
        let hidden = self.window_hidden.clone();

        self.rt.spawn(async move {
            let Ok(_permit) = sem.acquire().await else {
                let _ = tx.send(LoadedArtwork {
                    url,
                    is_hero,
                    image: None,
                    accent: None,
                });
                return;
            };
            let decoded = match http.get(&url).send().await {
                Ok(resp) if resp.status().is_success() => match resp.bytes().await {
                    Ok(bytes) => tokio::task::spawn_blocking(move || {
                        let dyn_img = image::load_from_memory(&bytes).ok()?;
                        let resized = if dyn_img.width() == size_px && dyn_img.height() == size_px {
                            dyn_img.to_rgba8()
                        } else {
                            dyn_img
                                .resize_to_fill(size_px, size_px, FilterType::Triangle)
                                .to_rgba8()
                        };
                        let size = [resized.width() as usize, resized.height() as usize];
                        let color = ColorImage::from_rgba_unmultiplied(size, resized.as_raw());
                        let accent = extract_accent_color(&color);
                        Some((color, accent))
                    })
                    .await
                    .ok()
                    .flatten(),
                    Err(_) => None,
                },
                _ => None,
            };
            let (image, accent) = match decoded {
                Some((img, acc)) => (Some(img), acc),
                None => (None, None),
            };
            let _ = tx.send(LoadedArtwork {
                url,
                is_hero,
                image,
                accent,
            });
            if !hidden.load(Ordering::Acquire) {
                ctx.request_repaint();
            }
        });
    }
}

fn hero_artwork_url(raw: &str) -> String {
    let trimmed = raw.trim();
    for pat in ["-large.", "-t200x200.", "-t300x300.", "-badge.", "-small.", "-tiny."] {
        if trimmed.contains(pat) {
            return trimmed.replace(pat, "-t500x500.");
        }
    }
    trimmed.to_string()
}

/// Zero-allocation single-pass extraction of a dark-mode-readable cover accent color.
pub fn extract_accent_color(img: &ColorImage) -> Option<Color32> {
    if img.pixels.is_empty() {
        return None;
    }
    let step = (img.pixels.len() / 512).max(1);
    let mut sum_r = 0.0f32;
    let mut sum_g = 0.0f32;
    let mut sum_b = 0.0f32;
    let mut weight_total = 0.0f32;

    for px in img.pixels.iter().step_by(step) {
        if px.a() < 128 {
            continue;
        }
        let r = px.r() as f32 / 255.0;
        let g = px.g() as f32 / 255.0;
        let b = px.b() as f32 / 255.0;
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let chroma = max - min;
        let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;

        if luma < 0.08 || luma > 0.92 || chroma < 0.14 {
            continue;
        }
        let sat = chroma / max.max(0.001);
        let mid_luma = 1.0 - (luma - 0.52).abs() * 1.6;
        let w = sat * sat * mid_luma.max(0.15);
        sum_r += r * w;
        sum_g += g * w;
        sum_b += b * w;
        weight_total += w;
    }

    if weight_total < 0.4 {
        return None;
    }

    let mut r = sum_r / weight_total;
    let mut g = sum_g / weight_total;
    let mut b = sum_b / weight_total;

    // Lift dim accents while keeping saturation tasteful (not neon).
    let max_c = r.max(g).max(b);
    if max_c > 0.01 && max_c < 0.72 {
        let boost = 0.76 / max_c;
        r = (r * boost).min(1.0);
        g = (g * boost).min(1.0);
        b = (b * boost).min(1.0);
    }
    // Gently pull extreme neon saturation slightly toward neutral for sharp dark-UI legibility.
    let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let mix = 0.14;
    r = r * (1.0 - mix) + luma.max(0.65) * mix;
    g = g * (1.0 - mix) + luma.max(0.65) * mix;
    b = b * (1.0 - mix) + luma.max(0.65) * mix;

    Some(Color32::from_rgb(
        (r.clamp(0.0, 1.0) * 255.0).round() as u8,
        (g.clamp(0.0, 1.0) * 255.0).round() as u8,
        (b.clamp(0.0, 1.0) * 255.0).round() as u8,
    ))
}
