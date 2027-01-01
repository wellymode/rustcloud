# Signing in

[Русская версия](#вход-в-аккаунт)

RustCloud signs in through your browser. There are no cookies or tokens to copy.

1. Open **Settings → Account** (or **For you**) and click **Sign in with SoundCloud**.
2. Your browser opens soundcloud.com. Sign in there and allow access.
3. Return to RustCloud. It finishes signing in on its own.

## Direct sign-in (beta)

Available in v1.2.1-beta, where it is the default. To switch, sign out and choose **Directly** or a gateway in **Settings → Account**.

1. Click **Sign in with SoundCloud**. A separate window of your Chromium browser (Chrome, Edge, Brave, Vivaldi) opens with an empty profile, so your everyday browser session is not touched.
2. Sign in on soundcloud.com. If Google refuses to sign in from that window, use your email and password.
3. RustCloud takes over the session from that window, closes it, and deletes the profile.

No third-party server is involved. The session is stored on your computer in `web_session.dat`, encrypted with Windows DPAPI, and is renewed right before a request that needs it. RustCloud drops it only when SoundCloud refuses it, for example after a password change.

Good to know:

- This uses SoundCloud's own web API unofficially, so SoundCloud can break it at any time. How long a session lasts in practice is still being tested.
- SoundCloud may ask for a CAPTCHA when you create or edit playlists. RustCloud cannot show it; make that change on soundcloud.com.

If it does not work for you, the gateways below are still there.

## Gateways
SoundCloud requires a registered app for its official sign-in, so this way goes through a third-party OAuth gateway. The gateway holds your SoundCloud token and forwards requests for likes, playlists, the feed, and streams. RustCloud never sees your password; it stores only the gateway session ID, encrypted with Windows DPAPI.

You can choose the gateway in **Settings → Account** before signing in:

| Gateway | Likes, follows, streaming | Feed | Mixes and history | Create, edit, and save playlists |
| --- | --- | --- | --- | --- |
| `motlysuana.org` (default) | Yes | Yes | Yes | No |
| `api.scdinternal.site` | Yes | Without reposts | No | Yes |

If the selected gateway does not respond during sign-in, RustCloud tries the others. **Settings → Account** shows which one you are signed in through.

Search, artist profiles, and public playlists use SoundCloud's public API and also work without signing in.

## Listening history on soundcloud.com

With direct sign-in, RustCloud adds the track to your history itself. Through a gateway, when you play a track, RustCloud asks the gateway for its stream, and the gateway requests it from SoundCloud on behalf of your account. That request is the only play signal available to the app: gateways have no separate way to write listening history. Downloads send it only when a track has no public stream.

## Signing out

**Settings → Account → Sign out** ends the session, direct or gateway. You can also revoke access in your SoundCloud account settings.

> The cookie-based sign-in from v1.1.3 has been removed. Its guide is kept [under the v1.1.3 tag](https://github.com/wellymode/rustcloud/blob/v1.1.3/docs/OAUTH_TOKEN_GUIDE.md).

---

# Вход в аккаунт

[English version](#signing-in)

RustCloud входит через браузер. Копировать куки и токены не нужно.

1. Откройте **Настройки → Аккаунт** (или **Для вас**) и нажмите **«Войти через SoundCloud»**.
2. В браузере откроется soundcloud.com. Войдите и разрешите доступ.
3. Вернитесь в RustCloud: вход завершится сам.

## Вход напрямую (бета)

Доступен в v1.2.1-beta и включён там по умолчанию. Чтобы сменить способ, выйдите из аккаунта и выберите **«Напрямую»** или шлюз в **Настройки → Аккаунт**.

1. Нажмите **«Войти через SoundCloud»**. Откроется отдельное окно вашего браузера на Chromium (Chrome, Edge, Brave, Vivaldi) с пустым профилем, поэтому сессия в обычном браузере не затрагивается.
2. Войдите на soundcloud.com. Если Google не даёт войти из этого окна, используйте почту и пароль.
3. RustCloud заберёт сессию из этого окна, закроет его и удалит профиль.

Сторонние серверы не участвуют. Сессия хранится на вашем компьютере в файле `web_session.dat`, зашифрована через Windows DPAPI и продлевается прямо перед запросом, которому она нужна. RustCloud забывает её, только если SoundCloud её отклонил, например после смены пароля.

Что важно знать:

- Это неофициальная работа с веб-API SoundCloud, и SoundCloud может сломать её в любой момент. Сколько сессия держится на практике, пока проверяется.
- При создании и изменении плейлистов SoundCloud может потребовать капчу. RustCloud не может её показать: сделайте это на soundcloud.com.

Если способ не подошёл, шлюзы ниже по-прежнему работают.

## Шлюзы
Для официального входа SoundCloud требует зарегистрированное приложение, поэтому этот способ работает через сторонний OAuth-шлюз. Шлюз хранит ваш токен SoundCloud и передаёт запросы лайков, плейлистов, ленты и стримов. Пароль RustCloud не видит; на диске лежит только идентификатор сессии шлюза, зашифрованный через Windows DPAPI.

Шлюз выбирается в **Настройки → Аккаунт** до входа:

| Шлюз | Лайки, подписки, стримы | Лента | Миксы и история | Создание, изменение и сохранение плейлистов |
| --- | --- | --- | --- | --- |
| `motlysuana.org` (по умолчанию) | Да | Да | Да | Нет |
| `api.scdinternal.site` | Да | Без репостов | Нет | Да |

Если выбранный шлюз не отвечает при входе, RustCloud пробует остальные. Через какой из них выполнен вход, видно в **Настройки → Аккаунт**.

Поиск, профили артистов и публичные плейлисты берутся из публичного API SoundCloud и работают без входа.

## История прослушиваний на soundcloud.com

При входе напрямую RustCloud сам добавляет трек в историю. При входе через шлюз RustCloud во время воспроизведения запрашивает стрим у шлюза, а шлюз — у SoundCloud от имени вашего аккаунта. Других способов сообщить о прослушивании у приложения нет: отдельной записи в историю шлюзы не дают. При скачивании он отправляется, только если у трека нет публичного стрима.

## Выход

**Настройки → Аккаунт → Выйти** завершает сессию, прямую или на шлюзе. Доступ можно отозвать и в настройках аккаунта SoundCloud.

> Вход по куки из v1.1.3 удалён. Старая инструкция осталась [под тегом v1.1.3](https://github.com/wellymode/rustcloud/blob/v1.1.3/docs/OAUTH_TOKEN_GUIDE.md#как-получить-oauth_token-из-браузера).
