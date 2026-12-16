# Обновления CS2RATE Publisher

Сборки Windows и архивы исходников публикуются в [GitHub Releases](https://github.com/slikscs2/cs2rate-publisher/releases). Эта папка содержит журнал изменений.

- [Последний выпуск](https://github.com/slikscs2/cs2rate-publisher/releases/latest)
- [Установщик Windows](https://github.com/slikscs2/cs2rate-publisher/releases/latest/download/CS2RATE_Publisher_Setup.msi)
- [Скачать последнюю версию EXE](https://github.com/slikscs2/cs2rate-publisher/releases/latest/download/CS2RATE_Publisher.exe)
- [Скачать ZIP для Windows](https://github.com/slikscs2/cs2rate-publisher/releases/latest/download/CS2RATE_Publisher_Windows.zip)
- [Скачать последнюю версию исходников](https://github.com/slikscs2/cs2rate-publisher/releases/latest/download/CS2RATE_Publisher_Rust_Source.zip)

## 2.6.0

- Кампании с текстом, ссылкой на обмен, скриншотами, списком групп и расписанием.
- Предпросмотр для Telegram, Facebook и Steam.
- Результаты по площадкам и группам с безопасным повтором при сбое до отправки.
- Дни недели и доступные часы для циклов.
- Резервные копии кампаний со скриншотами.
- Установщик MSI для текущего пользователя и ярлык в меню «Пуск». Портативные EXE и ZIP доступны отдельно.

[Страница выпуска v2.6.0](https://github.com/slikscs2/cs2rate-publisher/releases/tag/v2.6.0)

## 2.5.4

- Кнопка «Обновить» скачивает новый EXE, проверяет размер и SHA-256, заменяет программу и перезапускает её.
- Если новая версия не открывается, восстанавливается предыдущий EXE.
- Установка доступна, когда расписание остановлено. Настройки и браузерные профили остаются в той же папке данных.
- Прямое скачивание EXE остаётся доступным.

[Страница выпуска v2.5.4](https://github.com/slikscs2/cs2rate-publisher/releases/tag/v2.5.4)

## 2.5.3

- При запуске приложение проверяет последний стабильный выпуск на GitHub.
- Для новой версии появляется кнопка «Скачать EXE». Загрузка начинается по нажатию через браузер.
- Проверка обновлений работает в фоне, поэтому можно сразу пользоваться приложением.

[Страница выпуска v2.5.3](https://github.com/slikscs2/cs2rate-publisher/releases/tag/v2.5.3)

## 2.5.2

- «Открыть все группы Steam» открывает группы в назначенных браузерных профилях и заполняет доступные формы. Финальную публикацию подтверждает пользователь.
- В обсуждениях заголовок берётся из первой строки объявления. Уже введённый текст сохраняется.
- Подготовлены архивы приложения для Windows и исходников Rust.

[Страница выпуска v2.5.2](https://github.com/slikscs2/cs2rate-publisher/releases/tag/v2.5.2)
