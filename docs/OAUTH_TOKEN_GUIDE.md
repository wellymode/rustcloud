# How to Get Your SoundCloud `oauth_token`

[Русская версия](#как-получить-oauth_token-из-браузера)

RustCloud uses your SoundCloud `oauth_token` (`2-...`) directly against `api-v2.soundcloud.com` to load your exact **SoundCloud Home** shelves (*Get back to it*, *Mixed for you*, albums, mixes, cloud *Recently played*), *Following*, *Likes*, *Playlists*, and *Go+* streams.

> **Why manual copy instead of reading browser databases?**  
> RustCloud never reads or touches your browser's `Cookies` files on disk — keeping your browser security intact and avoiding antivirus false positives. Copying your own `oauth_token` from DevTools takes ~15 seconds and works in every browser (including Chrome / Edge / Brave with `v20` App-Bound Encryption).

> **Security:** Your token is encrypted locally on disk using **Windows DPAPI** (`CryptProtectData`), tied strictly to your Windows user account, and sent **only** to official SoundCloud servers (`api-v2.soundcloud.com`). Never share your `oauth_token` with anyone.

---

## Method 1 — Chrome, Edge, Brave, Opera, Vivaldi, Arc, Yandex, Helium (Chromium)

![Chromium DevTools Cookies](images/chromium-devtools-cookies.jpg)

1. Open [soundcloud.com](https://soundcloud.com) and make sure you are signed in.
2. Press **`F12`** (or `Ctrl + Shift + I`) to open **DevTools**.
3. Open the **`Application`** tab (if hidden, click `>>` on the DevTools top bar).
4. In the left sidebar, expand **`Storage` → `Cookies`** and click **`https://soundcloud.com`**.
5. Find the row named **`oauth_token`** (for example, starting with `2-...` or another SoundCloud token format).
6. Click the row, select the value in the **`Cookie Value`** box at the bottom, and press **`Ctrl + C`**.

---

## Method 2 — Firefox, Zen, LibreWolf, Floorp, Waterfox

![Firefox DevTools Cookies](images/firefox-devtools-cookies.jpg)

1. Open [soundcloud.com](https://soundcloud.com) while signed in.
2. Press **`F12`** (or `Shift + F9` to jump straight to Storage).
3. Open the **`Storage`** tab.
4. Expand **`Cookies`** on the left and select **`https://soundcloud.com`**.
5. Locate **`oauth_token`**, double-click its **`Value`** (`2-...`), and press **`Ctrl + C`**.

---

## Method 3 — Universal Fallback (`Copy as cURL` — Any Browser, Including Safari)

![Network Copy as cURL](images/network-copy-curl.jpg)

Works in **every** browser without hunting through cookie tables:

1. Open [soundcloud.com](https://soundcloud.com) and press **`F12`**.
2. Switch to the **`Network`** tab and type `api-v2` into the filter box.
3. Reload the page (`F5`) so requests appear.
4. Right-click any request to `api-v2.soundcloud.com` (for example `me?...` or `mixed-selections?...`) → **`Copy`** → **`Copy as cURL`** (or `Copy Request Headers`).
5. Paste the entire copied snippet straight into RustCloud — RustCloud's smart parser automatically extracts the `2-...` token and discards everything else.

---

## Final Step — Paste into RustCloud

![Paste into RustCloud](images/rustcloud-paste-token.jpg)

1. Open RustCloud → **`For you`** (or **`Settings` → `Account`**).
2. Click the **`2-... or Cookie header`** input field and press **`Ctrl + V`**.
3. Click **`Sign in`** (or press `Enter`).

RustCloud accepts any of these formats automatically:
- Raw token (`2-298612-...`)
- `Authorization: OAuth 2-...` header
- `Cookie: ... oauth_token=2-...` header
- Full `Copy as cURL` snippet
- Netscape `cookies.txt` or Cookie-Editor JSON export

---

# Как получить `oauth_token` из браузера

[English version](#how-to-get-your-soundcloud-oauth_token)

RustCloud использует ваш `oauth_token` (`2-...`) напрямую для запросов к `api-v2.soundcloud.com`, чтобы загружать оригинальную главную страницу SoundCloud (**Get back to it**, **Mixed for you**, альбомы, миксы, облачную историю прослушиваний), **Подписки**, **Лайки**, **Плейлисты** и **Go+**.

> **Почему копирование вручную, а не чтение базы браузера?**  
> RustCloud принципиально не лезет в файлы `Cookies` ваших браузеров на диске — это безопаснее, не вызывает ложных срабатываний антивирусов и работает в абсолютно любом браузере (включая Chrome / Edge / Brave с шифрованием `v20`). Скопировать свой `oauth_token` из DevTools занимает ~15 секунд.

> **Безопасность:** токен шифруется локально на диске средствами **Windows DPAPI** (`CryptProtectData`), привязан только к вашей учётной записи Windows и отправляется **исключительно** на официальные серверы SoundCloud (`api-v2.soundcloud.com`). Никому не передавайте свой `oauth_token`.

---

## Способ 1 — Chrome, Edge, Brave, Opera, Vivaldi, Arc, Яндекс, Helium (Chromium)

![Chromium DevTools Cookies](images/chromium-devtools-cookies.jpg)

1. Откройте [soundcloud.com](https://soundcloud.com) и убедитесь, что вы вошли в аккаунт.
2. Нажмите **`F12`** (или `Ctrl + Shift + I`), чтобы открыть **DevTools**.
3. Перейдите на вкладку **`Application`** / **`Приложение`** (если её не видно, нажмите `>>` на верхней панели DevTools).
4. В левом меню раскройте **`Storage` → `Cookies`** (**Хранилище → Файлы cookie**) и выберите **`https://soundcloud.com`**.
5. Найдите строку **`oauth_token`** (например, вида `2-...` или другого формата SoundCloud).
6. Выделите строку, скопируйте значение из поля **`Cookie Value`** внизу (`Ctrl + C`).

---

## Способ 2 — Firefox, Zen, LibreWolf, Floorp, Waterfox

![Firefox DevTools Cookies](images/firefox-devtools-cookies.jpg)

1. Откройте [soundcloud.com](https://soundcloud.com) (нужно быть авторизованным).
2. Нажмите **`F12`** (или `Shift + F9` для быстрого перехода в Хранилище).
3. Перейдите на вкладку **`Storage`** / **`Хранилище`**.
4. Раскройте **`Cookies`** (**Куки**) слева и выберите **`https://soundcloud.com`**.
5. Найдите **`oauth_token`**, дважды кликните по значению (`2-...`) и нажмите **`Ctrl + C`**.

---

## Способ 3 — Универсальный (`Copy as cURL` — любой браузер, включая Safari)

![Network Copy as cURL](images/network-copy-curl.jpg)

Работает в **абсолютно любом** браузере, даже не заходя в список куки:

1. Откройте [soundcloud.com](https://soundcloud.com) и нажмите **`F12`**.
2. Откройте вкладку **`Network`** / **`Сеть`** и введите `api-v2` в поле фильтра.
3. Обновите страницу (`F5`), чтобы появились запросы.
4. Нажмите правой кнопкой мыши по любому запросу к `api-v2.soundcloud.com` (например `me?...` или `mixed-selections?...`) → **`Copy`** → **`Copy as cURL`** (**Копировать → Копировать как cURL**).
5. Вставьте весь скопированный текст прямо в RustCloud — умный парсер сам вытащит токен `2-...` и отбросит всё лишнее.

---

## Финальный шаг — вставка в RustCloud

![Вставка токена в RustCloud](images/rustcloud-paste-token.jpg)

1. Откройте RustCloud → вкладку **«Для вас»** (или **«Настройки» → «Аккаунт»**).
2. Нажмите на поле **«2-... или Cookie»** и нажмите **`Ctrl + V`**.
3. Нажмите **«Войти»** (или `Enter`).

RustCloud автоматически распознаёт любой формат:
- Чистый токен (`2-298612-...`)
- Заголовок `Authorization: OAuth 2-...`
- Заголовок `Cookie: ... oauth_token=2-...`
- Полный `Copy as cURL` из вкладки Network
- Файл Netscape `cookies.txt` или экспорт JSON из Cookie-Editor
