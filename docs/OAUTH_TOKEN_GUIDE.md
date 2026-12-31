# Signing in

[Русская версия](#вход-в-аккаунт)

RustCloud signs in through your browser. There are no cookies or tokens to copy.

1. Open **Settings → Account** (or **For you**) and click **Sign in with SoundCloud**.
2. Your browser opens soundcloud.com. Sign in there and allow access.
3. Return to RustCloud. It finishes signing in on its own.

## Gateways

SoundCloud requires a registered app for sign-in, so RustCloud goes through a third-party OAuth gateway. The gateway holds your SoundCloud token and forwards requests for likes, playlists, the feed, and streams. RustCloud never sees your password; it stores only the gateway session ID, encrypted with Windows DPAPI.

You can choose the gateway in **Settings → Account** before signing in:

| Gateway | Likes, follows, streaming | Feed | Mixes and history | Create, edit, and save playlists |
| --- | --- | --- | --- | --- |
| `motlysuana.org` (default) | Yes | Yes | Yes | No |
| `api.scdinternal.site` | Yes | Without reposts | No | Yes |

If the selected gateway does not respond during sign-in, RustCloud tries the others. **Settings → Account** shows which one you are signed in through.

Search, artist profiles, and public playlists use SoundCloud's public API and also work without signing in.

## Listening history on soundcloud.com

When you play a track, RustCloud asks the gateway for its stream, and the gateway requests it from SoundCloud on behalf of your account. That request is the only play signal available to the app: gateways have no separate way to write listening history. Downloads send it only when a track has no public stream.

## Signing out

**Settings → Account → Sign out** ends the gateway session. You can also revoke access in your SoundCloud account settings.

> The cookie-based sign-in from v1.1.3 has been removed. Its guide is kept [under the v1.1.3 tag](https://github.com/wellymode/rustcloud/blob/v1.1.3/docs/OAUTH_TOKEN_GUIDE.md).

---

# Вход в аккаунт

[English version](#signing-in)

RustCloud входит через браузер. Копировать куки и токены не нужно.

1. Откройте **Настройки → Аккаунт** (или **Для вас**) и нажмите **«Войти через SoundCloud»**.
2. В браузере откроется soundcloud.com. Войдите и разрешите доступ.
3. Вернитесь в RustCloud: вход завершится сам.

## Шлюзы

Для входа SoundCloud требует зарегистрированное приложение, поэтому RustCloud работает через сторонний OAuth-шлюз. Шлюз хранит ваш токен SoundCloud и передаёт запросы лайков, плейлистов, ленты и стримов. Пароль RustCloud не видит; на диске лежит только идентификатор сессии шлюза, зашифрованный через Windows DPAPI.

Шлюз выбирается в **Настройки → Аккаунт** до входа:

| Шлюз | Лайки, подписки, стримы | Лента | Миксы и история | Создание, изменение и сохранение плейлистов |
| --- | --- | --- | --- | --- |
| `motlysuana.org` (по умолчанию) | Да | Да | Да | Нет |
| `api.scdinternal.site` | Да | Без репостов | Нет | Да |

Если выбранный шлюз не отвечает при входе, RustCloud пробует остальные. Через какой из них выполнен вход, видно в **Настройки → Аккаунт**.

Поиск, профили артистов и публичные плейлисты берутся из публичного API SoundCloud и работают без входа.

## История прослушиваний на soundcloud.com

При воспроизведении RustCloud запрашивает стрим у шлюза, а шлюз — у SoundCloud от имени вашего аккаунта. Других способов сообщить о прослушивании у приложения нет: отдельной записи в историю шлюзы не дают. При скачивании он отправляется, только если у трека нет публичного стрима.

## Выход

**Настройки → Аккаунт → Выйти** завершает сессию на шлюзе. Доступ можно отозвать и в настройках аккаунта SoundCloud.

> Вход по куки из v1.1.3 удалён. Старая инструкция осталась [под тегом v1.1.3](https://github.com/wellymode/rustcloud/blob/v1.1.3/docs/OAUTH_TOKEN_GUIDE.md#как-получить-oauth_token-из-браузера).
