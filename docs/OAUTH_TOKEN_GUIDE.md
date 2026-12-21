<a id="how-to-get-your-soundcloud-oauth_token"></a>
# How to Get Your SoundCloud `oauth_token` & `oauth_refresh_token`

[Русская версия](#как-получить-oauth_token-из-браузера)

RustCloud connects directly to `api-v2.soundcloud.com` using your browser's SoundCloud cookies to load your exact **SoundCloud Home** shelves (*Get back to it*, *Mixed for you*, *Daily Drops*, albums, mixes, cloud *Recently played*), *Following*, *Likes*, *Playlists*, and *Go+* streams.

Copy **both** cookies so your session stays signed in automatically:
- **`oauth_token`** — required for API requests (modern SoundCloud web JWT tokens expire in **~1 hour**).
- **`oauth_refresh_token`** — recommended; lets RustCloud automatically renew `oauth_token` before expiry so your session lasts **weeks/months** instead of 1 hour.

> **Recommended: Use an Incognito / Private window (prevents session conflicts)**  
> SoundCloud uses **single-use rotating** `oauth_refresh_token` cookies. If you copy cookies from your main browser and keep using `soundcloud.com` there, whichever refreshes first (your browser or RustCloud) invalidates the other's refresh token.  
> **Best practice:** sign in to [soundcloud.com](https://soundcloud.com) in a **new Incognito / Private window**, copy both `oauth_token` and `oauth_refresh_token`, paste them into RustCloud, and **simply close the incognito window** *(do not click Sign out)*. That way only RustCloud owns the refresh chain.

> **Why manual copy instead of reading browser databases?**  
> RustCloud never reads or touches your browser's `Cookies` files on disk — keeping your browser security intact and avoiding antivirus false positives. Copying both cookies from DevTools takes ~20 seconds and works in every browser (including Chrome / Edge / Brave with `v20` App-Bound Encryption).

> **Security:** Both tokens are encrypted locally on disk using **Windows DPAPI** (`CryptProtectData`), tied strictly to your Windows user account, and sent **only** to official SoundCloud servers (`api-v2.soundcloud.com`, `secure.soundcloud.com`, `soundcloud.com`). Never share your tokens with anyone.

---

## Method 1 — Chrome, Edge, Brave, Opera, Vivaldi, Arc, Yandex, Helium (Chromium)

![Chromium DevTools Cookies](images/chromium-devtools-cookies.jpg)

1. Open [soundcloud.com](https://soundcloud.com) (ideally in an **Incognito** window) and sign in.
2. Press **`F12`** (or `Ctrl + Shift + I`) to open **DevTools**.
3. Open the **`Application`** tab (if hidden, click `>>` on the DevTools top bar).
4. In the left sidebar, expand **`Storage` → `Cookies`** and click **`https://soundcloud.com`**.
5. Find **`oauth_token`**, click the row, copy its value from the **`Cookie Value`** box at the bottom (`Ctrl + C`), and paste it into the **first field** in RustCloud.
6. In the same cookie table, find **`oauth_refresh_token`**, copy its **`Cookie Value`** (`Ctrl + C`), and paste it into the **second field** in RustCloud.
7. If you used an Incognito window, simply **close** the window without clicking *Sign out*.

---

## Method 2 — Firefox, Zen, LibreWolf, Floorp, Waterfox

![Firefox DevTools Cookies](images/firefox-devtools-cookies.jpg)

1. Open [soundcloud.com](https://soundcloud.com) (ideally in a **Private** window) and sign in.
2. Press **`F12`** (or `Shift + F9` to jump straight to Storage).
3. Open the **`Storage`** tab.
4. Expand **`Cookies`** on the left and select **`https://soundcloud.com`**.
5. Locate **`oauth_token`**, double-click its **`Value`**, press **`Ctrl + C`**, and paste it into the **first field** in RustCloud.
6. Locate **`oauth_refresh_token`** in the same list, copy its **`Value`**, and paste it into the **second field** in RustCloud.
7. If you used a Private window, simply **close** it without clicking *Sign out*.

---

## Method 3 — One-Paste Export via Cookie-Editor (Copies Both at Once)

If you use the **Cookie-Editor** browser extension:

1. Open [soundcloud.com](https://soundcloud.com) while signed in (ideally in an Incognito/Private window with Cookie-Editor allowed in private mode).
2. Click the **Cookie-Editor** extension icon → **`Export`** → **`Export as JSON`**.
3. Paste the entire JSON into the **first field** in RustCloud — RustCloud automatically extracts **both** `oauth_token` and `oauth_refresh_token` (including `HttpOnly` cookies) in one paste.

---

## Method 4 — Universal Fallback (`Copy as cURL` — Any Browser, Including Safari)

![Network Copy as cURL](images/network-copy-curl.jpg)

Works in **every** browser without hunting through cookie tables:

1. Open [soundcloud.com/discover](https://soundcloud.com/discover) and press **`F12`**.
2. Switch to the **`Network`** tab and reload the page (`F5`).
3. Find the main page request to **`soundcloud.com`** (for example `discover` at the top of the list — its `Cookie:` header includes **both** `oauth_token` and `oauth_refresh_token`), right-click it → **`Copy`** → **`Copy as cURL`** (or `Copy Request Headers`).
   - *Note:* Copying an `api-v2.soundcloud.com` request also works, though it usually contains only `oauth_token` (without `oauth_refresh_token`).
4. Paste the entire copied snippet straight into the **first field** in RustCloud — RustCloud's smart parser automatically extracts both tokens and discards everything else.

---

## Final Step — Paste into RustCloud

![Paste into RustCloud](images/rustcloud-paste-token.jpg)

1. Open RustCloud → **`For you`** (or **`Settings` → `Account`**).
2. Paste `oauth_token` (or full Cookie-Editor JSON / `Copy as cURL`) into **`oauth_token, Cookie-Editor JSON, or cURL`**.
3. If you copied the two cookies separately from DevTools, paste `oauth_refresh_token` into **`oauth_refresh_token (optional — keeps session alive)`**.
4. Click **`Sign in`** (or press `Enter`).

> **Already signed in with only `oauth_token`?**  
> You don't need to sign out — open **`Settings` → `Account`** and paste `oauth_refresh_token` (or Cookie-Editor JSON) to enable automatic session renewal immediately.

RustCloud accepts any of these formats automatically:
- Separate **`oauth_token`** + **`oauth_refresh_token`** values from DevTools
- **Cookie-Editor JSON** export (auto-extracts both)
- Full **`Copy as cURL`** or `Cookie: ...` header (auto-extracts both when present)
- Netscape **`cookies.txt`** export (auto-extracts both)
- `Authorization: OAuth ...` header or raw `oauth_token`

---

<a id="как-получить-oauth_token-из-браузера"></a>
# Как получить `oauth_token` и `oauth_refresh_token` из браузера

[English version](#how-to-get-your-soundcloud-oauth_token)

RustCloud подключается напрямую к `api-v2.soundcloud.com` по вашим cookie SoundCloud, чтобы загружать оригинальную главную страницу (**Get back to it**, **Mixed for you**, **Daily Drops**, альбомы, миксы, облачную историю прослушиваний), **Подписки**, **Лайки**, **Плейлисты** и **Go+**.

Лучше копировать сразу **оба** cookie, чтобы сессия не слетала:
- **`oauth_token`** — основной токен для запросов к API (современные веб-токены JWT от SoundCloud живут **~1 час**).
- **`oauth_refresh_token`** — рекомендуется; позволяет RustCloud автоматически обновлять `oauth_token` до истечения срока, благодаря чему сессия держится **неделями и месяцами**, а не 1 час.

> **Совет: войдите через окно Инкогнито (чтобы сессия не конфликтовала с браузером)**  
> У SoundCloud `oauth_refresh_token` **одноразовый (с ротацией)**. Если скопировать куки из основного браузера и продолжать сидеть в нём на `soundcloud.com`, то при первом же обновлении токена в браузере (или в RustCloud) старый refresh-токен у второго клиента перестанет работать.  
> **Как сделать идеально:** откройте [soundcloud.com](https://soundcloud.com) в **окне Инкогнито / Приватном окне**, войдите в аккаунт, скопируйте оба cookie (`oauth_token` и `oauth_refresh_token`), вставьте их в RustCloud и **просто закройте окно инкогнито** *(не нажимая «Выйти»)*. Тогда цепочкой обновления токенов будет владеть только RustCloud.

> **Почему копирование вручную, а не чтение базы браузера?**  
> RustCloud принципиально не лезет в файлы `Cookies` ваших браузеров на диске — это безопаснее, не вызывает ложных срабатываний антивирусов и работает в абсолютно любом браузере (включая Chrome / Edge / Brave с шифрованием `v20`). Скопировать оба cookie из DevTools занимает ~20 секунд.

> **Безопасность:** оба токена шифруются локально на диске средствами **Windows DPAPI** (`CryptProtectData`), привязаны только к вашей учётной записи Windows и отправляются **исключительно** на официальные серверы SoundCloud (`api-v2.soundcloud.com`, `secure.soundcloud.com`, `soundcloud.com`). Никому не передавайте свои токены.

---

## Способ 1 — Chrome, Edge, Brave, Opera, Vivaldi, Arc, Яндекс, Helium (Chromium)

![Chromium DevTools Cookies](images/chromium-devtools-cookies.jpg)

1. Откройте [soundcloud.com](https://soundcloud.com) (желательно в **окне Инкогнито**) и войдите в аккаунт.
2. Нажмите **`F12`** (или `Ctrl + Shift + I`), чтобы открыть **DevTools**.
3. Перейдите на вкладку **`Application`** / **`Приложение`** (если её не видно, нажмите `>>` на верхней панели DevTools).
4. В левом меню раскройте **`Storage` → `Cookies`** (**Хранилище → Файлы cookie**) и выберите **`https://soundcloud.com`**.
5. Найдите строку **`oauth_token`**, скопируйте значение из поля **`Cookie Value`** внизу (`Ctrl + C`) и вставьте в **первое поле** в RustCloud.
6. В этой же таблице найдите строку **`oauth_refresh_token`**, скопируйте её **`Cookie Value`** (`Ctrl + C`) и вставьте во **второе поле** в RustCloud.
7. Если использовали окно Инкогнито — просто **закройте** его, не нажимая *Выйти*.

---

## Способ 2 — Firefox, Zen, LibreWolf, Floorp, Waterfox

![Firefox DevTools Cookies](images/firefox-devtools-cookies.jpg)

1. Откройте [soundcloud.com](https://soundcloud.com) (желательно в **Приватном окне**) и войдите в аккаунт.
2. Нажмите **`F12`** (или `Shift + F9` для быстрого перехода в Хранилище).
3. Перейдите на вкладку **`Storage`** / **`Хранилище`**.
4. Раскройте **`Cookies`** (**Куки**) слева и выберите **`https://soundcloud.com`**.
5. Найдите **`oauth_token`**, дважды кликните по значению (`Value`), нажмите **`Ctrl + C`** и вставьте в **первое поле** в RustCloud.
6. Найдите **`oauth_refresh_token`** в том же списке, скопируйте его значение и вставьте во **второе поле** в RustCloud.
7. Если использовали Приватное окно — просто **закройте** его, не нажимая *Выйти*.

---

## Способ 3 — Вставка в один клик через Cookie-Editor (сразу оба cookie)

Если у вас установлено расширение **Cookie-Editor**:

1. Откройте [soundcloud.com](https://soundcloud.com) в авторизованном аккаунте (лучше в Инкогнито с разрешением для Cookie-Editor).
2. Нажмите на иконку **Cookie-Editor** → **`Export`** → **`Export as JSON`**.
3. Вставьте весь JSON в **первое поле** в RustCloud — парсер сам извлечёт **оба** cookie (`oauth_token` и `oauth_refresh_token`, включая `HttpOnly`) за одну вставку.

---

## Способ 4 — Универсальный (`Copy as cURL` — любой браузер, включая Safari)

![Network Copy as cURL](images/network-copy-curl.jpg)

Работает в **абсолютно любом** браузере, даже не заходя в таблицу куки:

1. Откройте [soundcloud.com/discover](https://soundcloud.com/discover) и нажмите **`F12`**.
2. Откройте вкладку **`Network`** / **`Сеть`** и обновите страницу (`F5`).
3. Найдите основной запрос самой страницы к **`soundcloud.com`** (например `discover` в самом верху списка — в его заголовке `Cookie:` передаются **оба** `oauth_token` и `oauth_refresh_token`), нажмите по нему правой кнопкой мыши → **`Copy`** → **`Copy as cURL`** (**Копировать → Копировать как cURL**).
   - *Примечание:* запрос к `api-v2.soundcloud.com` тоже подойдёт, но в нём обычно есть только `oauth_token` (без `oauth_refresh_token`).
4. Вставьте весь скопированный текст прямо в **первое поле** в RustCloud — умный парсер сам вытащит оба токена и отбросит всё лишнее.

---

## Финальный шаг — вставка в RustCloud

![Вставка токена в RustCloud](images/rustcloud-paste-token.jpg)

1. Откройте RustCloud → вкладку **«Для вас»** (или **«Настройки» → «Аккаунт»**).
2. Вставьте `oauth_token` (или полный JSON из Cookie-Editor / `Copy as cURL`) в поле **«oauth_token, JSON из Cookie-Editor или cURL»**.
3. Если копировали куки по отдельности из DevTools, вставьте `oauth_refresh_token` в поле **«oauth_refresh_token (опционально — чтобы сессия не слетала)»**.
4. Нажмите **«Войти»** (или `Enter`).

> **Уже вошли раньше только с `oauth_token`?**  
> Выходить из аккаунта не нужно — откройте **«Настройки» → «Аккаунт»** и вставьте `oauth_refresh_token` (или JSON из Cookie-Editor), чтобы сразу включить автообновление сессии.

RustCloud автоматически распознаёт любой формат:
- Отдельные значения **`oauth_token`** + **`oauth_refresh_token`** из DevTools
- Экспорт **JSON из Cookie-Editor** (извлекает оба автоматически)
- Полный **`Copy as cURL`** или заголовок `Cookie: ...` (извлекает оба, если есть в заголовке)
- Файл Netscape **`cookies.txt`** (извлекает оба автоматически)
- Заголовок `Authorization: OAuth ...` или чистый `oauth_token`
