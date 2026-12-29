# Localization fix list

Audit of 2026-12-28. This was the list of what to fix.

## Status, 2026-12-29

Machine fixes by `gpt-6-luna` were applied: 27 translations changed. 1 listed items were judged correct as they stand (mostly names and loanwords) and left alone. Variables and alphabets were checked by script; no native speaker has reviewed the wording. The findings below are the original audit.

## How this was checked

- **Scripted checks, every string:** 47,190 translations across 33 locales.
- **Model review, sample only:** `gpt-6-luna` read 1,320 translations (2.8% of the total). Strings outside the sample have not been reviewed for meaning.
- Findings are machine judgements. Confirm each before changing it.
- `fix-list.json` beside this file lists every item.

## Summary

| Check | Translations | Distinct strings |
| --- | ---: | ---: |
| Left in English or wrong script | 1 | 1 |
| Model review: high | 2 | |
| Model review: medium | 22 | |
| Model review: low | 3 | |

## Model review findings

| Severity | Locale | Key | English | Now | Problem | Suggested |
| --- | --- | --- | --- | --- | --- | --- |
| high | fa | `Optional broader accept-all toggle; not required here becaus…` | `Optional broader accept-all toggle; not required here because the compatible-client servic…` | `گزینهٔ اختیاری پذیرش همهٔ اتصال‌ها؛ اینجا نیازی به آن نیست، چون سرویس کلاینت سازگار از طری…` | It says rejecting untrusted connections is not active, reversing the intended security claim. | `گزینهٔ اختیاری پذیرش گستردهٔ همهٔ اتصال‌ها؛ اینجا لازم نیست، چون سرویس کلاینت سازگار از طر…` |
| high | hu | `Reannounce to trackers` | `Reannounce to trackers` | `Újrabejelentkezés a trackereknél` | This means logging in again at trackers, not sending another announcement. | `Újrahirdetés a trackereknek` |
| medium | cs | `Downloading, but no current download rate` | `Downloading, but no current download rate` | `Stahování probíhá, aktuální rychlost stahování je ale nulová` | The translation says the current download speed is zero, which is more specific than “no current rate.” | `Stahování probíhá, ale aktuální rychlost stahování není k dispozici` |
| medium | fa | `This torrent is parked by Swarm Switch; use Restore private …` | `This torrent is parked by Swarm Switch; use Restore private swarm` | `این تورنت با «تغییر گروه همتاها» کنار گذاشته شده است؛ از گزینهٔ «بازیابی شبکهٔ همتایان خصو…` | It renames the branded feature Swarm Switch as a generic peer-group change. | `این تورنت با Swarm Switch کنار گذاشته شده است؛ از گزینهٔ «بازیابی شبکهٔ همتایان خصوصی» است…` |
| medium | fr | `This torrent is parked by Swarm Switch; use Restore private …` | `This torrent is parked by Swarm Switch; use Restore private swarm` | `Ce torrent est en attente à la suite du changement d’essaim ; utilisez « Restaurer l’essai…` | The translation describes the torrent as waiting, not parked by the named feature. | `Ce torrent a été mis de côté par Swarm Switch ; utilisez « Restaurer l’essaim privé ».` |
| medium | he | `Bulk save path` | `Bulk save path` | `נתיב שמירה משותף` | משותף means shared; it misses the bulk action meaning. | `נתיב שמירה קבוצתית` |
| medium | hu | `Missing data is being downloaded again in place, which also …` | `Missing data is being downloaded again in place, which also repairs hardlinked copies. Che…` | `A hiányzó adatok újra letöltődnek az eredeti helyükre, így a merev hivatkozással létrehozo…` | “In place” means at the existing location, not merely the original location. | `A hiányzó adatok újra letöltődnek a helyükre, így a hardlinkelt másolatok is helyreállnak.…` |
| medium | hu | `torrent resumed` | `torrent resumed` | `A torrent átvitele folytatódott` | This says the torrent transfer resumed, while the source says the torrent itself resumed. | `A torrent folytatódott` |
| medium | id | `Open requests` | `Open requests` | `Permintaan terbuka` | “Permintaan terbuka” means open requests as a noun, not a command to open them. | `Buka permintaan` |
| medium | it | `Always rate these paths as Strong` | `Always rate these paths as Strong` | `Valuta sempre questi percorsi come Forti` | The adjective should agree in gender and number with “percorsi.” | `Valuta sempre questi percorsi come Forti` |
| medium | ja | `Bulk save path` | `Bulk save path` | `複数のトレントの保存先` | This means the save location for multiple torrents, not a bulk save path. | `一括保存パス` |
| medium | ja | `Open requests` | `Open requests` | `処理中のリクエスト` | This means requests in progress, not open requests. | `未処理のリクエスト` |
| medium | kk | `Downloading, but no current download rate` | `Downloading, but no current download rate` | `Жүктеп алу жүріп жатыр, бірақ қазір жылдамдық нөлге тең` | Says the current speed is zero, while the source only says no rate is currently reported. | `Жүктеп алу жүріп жатыр, бірақ қазір жүктеп алу жылдамдығы көрсетілмейді` |
| medium | kk | `Reset custom lines` | `Reset custom lines` | `Арнайы жолдарды қалпына келтіру` | “Lines” means custom text lines here; the translation says special paths. | `Арнайы жолдарды әдепкі күйге қайтару` |
| medium | nb | `Sequential toggled` | `Sequential toggled` | `Sekvensiell nedlasting slått av eller på` | Adds an either-on-or-off meaning; the source says the sequential setting was toggled. | `Sekvensiell nedlasting vekslet` |
| medium | nb | `Tracker scrape: {seeds} seeds, {peers} peers` | `Tracker scrape: {seeds} seeds, {peers} peers` | `Trackeroppslag: {seeds} seedere, {peers} deltakere` | “Participants” is broader than peers in the tracker scrape context. | `Trackeroppslag: {seeds} seedere, {peers} peerer` |
| medium | uk | `qBittorrent preferences updated backend user agent` | `qBittorrent preferences updated backend user agent` | `Налаштування qBittorrent оновили агент користувача на сервері` | “On the server” changes “backend” into a physical server location. | `Налаштування qBittorrent оновили агент користувача в бекенді` |
| medium | uz | `No active uTP runtime transport path ({policy})` | `No active uTP runtime transport path ({policy})` | `Ish vaqtida faol uTP transport yo‘li yo‘q ({policy})` | “Runtime” is rendered as “during runtime,” obscuring that it modifies the transport path. | `Faol uTP ish vaqti transport yo‘li yo‘q ({policy})` |
| medium | uz | `qBittorrent preferences updated backend user agent` | `qBittorrent preferences updated backend user agent` | `qBittorrent sozlamalari server qismidagi foydalanuvchi agentini yangiladi` | “Server side” is narrower than the source’s “backend.” | `qBittorrent sozlamalari backend foydalanuvchi agentini yangiladi` |
| medium | vi | `Hold completion until synced` | `Hold completion until synced` | `Giữ hoàn thành cho đến khi được đồng bộ hóa` | The translation suggests holding completion itself, rather than delaying completion until sync finishes. | `Chờ đồng bộ hóa xong rồi mới đánh dấu hoàn tất` |
| medium | vi | `No active uTP runtime transport path ({policy})` | `No active uTP runtime transport path ({policy})` | `Không có đường dẫn vận chuyển thời gian chạy uTP đang hoạt động ({policy})` | The wording makes runtime sound like a transport duration instead of a property of the path. | `Không có đường truyền uTP đang hoạt động trong thời gian chạy ({policy})` |
| medium | zh-Hans | `Hold completion until synced` | `Hold completion until synced` | `保持完成直到同步` | The translation says to keep something completed until sync, reversing the intended timing. | `同步完成后再标记为完成` |
| medium | zh-Hant | `dormant torrents restored from database` | `dormant torrents restored from database` | `已從數據庫恢復休眠的 torrent` | 「數據庫」 is mainland usage; Traditional Chinese UI convention is 「資料庫」. | `已從資料庫恢復休眠的 torrent` |
| medium | zh-Hant | `inconsistent hybrid torrent layout: v1 file indexes are not …` | `inconsistent hybrid torrent layout: v1 file indexes are not contiguous` | `混合 torrent 佈局不一致：v1 文件索引不連續` | 「文件」 means documents in this context; torrent data files should be 「檔案」. | `混合 torrent 佈局不一致：v1 檔案索引不連續` |
| low | fr | `Edited: {count}` | `Edited: {count}` | `Edité : {count}` | The past participle should agree with the masculine plural implied by the edited items. | `Modifiés : {count}` |
| low | id | `invalid piece length: {value0}` | `invalid piece length: {value0}` | `panjang piece tidak valid: {value0}` | The technical term “piece” is left in English in an otherwise translated error. | `panjang bagian tidak valid: {value0}` |
| low | id | `torrent resumed` | `torrent resumed` | `torrent dilanjutkan` | The untranslated English noun is unnecessary in this UI message. | `Torrent dilanjutkan` |

## Left in English or wrong script

Identical to english, or no characters of the language's script; check, some are names.

By locale: it 1

| Catalog | Key | English | Locales |
| --- | --- | --- | --- |
| `web` | `Max per host` | `Max per host` | it |
