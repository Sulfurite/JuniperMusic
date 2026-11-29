# Juniper Music

Нативный клиент Apple Music для Windows 11 x64. Интерфейс основан на egui, воспроизведение использует Apple Music Native Core 0.2.0.

## Сборка и запуск

Понадобятся Rust с целью x86_64-pc-windows-msvc, инструменты MSVC и Windows SDK.

~~~powershell
cargo build --release --locked
.\target\release\juniper-music.exe
~~~

При первом запуске Juniper ищет установленное ядро и сохранённую сессию. Путь к ядру, папкам данных, runtime и сессии можно задать в разделе «Настройки → Пути Native Core». Относительные пути считаются от папки приложения. Если ядро отсутствует, Juniper скачает опубликованный архив Windows x64 и сверит SHA-256.

Настройки и очередь хранятся в %LOCALAPPDATA%\JuniperMusic\settings.json. Папка сессии защищается Windows EFS. Для неё нужен локальный том NTFS с поддержкой EFS. Существующая сессия остаётся в своей папке.

Ctrl+L открывает поиск. Двойной щелчок или Enter на выбранной строке запускает трек. Правая кнопка мыши открывает действия очереди и избранного. По пробелу можно поставить плеер на паузу или продолжить, когда фокус свободен.

[Native Core 0.2.0](https://github.com/InkCitrus/apple-music-native-core/releases/tag/v0.2.0) · [Протокол](https://github.com/InkCitrus/apple-music-native-core/blob/v0.2.0/docs/PROTOCOL.md) · [Лицензия шрифта Inter](assets/Inter-OFL.txt)
