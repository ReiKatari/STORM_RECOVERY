<p align="center">
  <img src="assets/icon.png" alt="STORM RECOVERY" width="128" height="128"/>
</p>

<h1 align="center">STORM RECOVERY</h1>

<p align="center">
  <img src="https://img.shields.io/badge/Rust-Native-8b5cf6?style=for-the-badge&logo=rust&logoColor=white" alt="Rust"/>
  <img src="https://img.shields.io/badge/NVMe_SSD-TRIM_Aware-06b6d4?style=for-the-badge" alt="NVMe TRIM Aware"/>
  <img src="https://img.shields.io/badge/WebView2-Edge-3b82f6?style=for-the-badge" alt="WebView2"/>
  <img src="https://img.shields.io/badge/NTFS_ReFS_FAT_exFAT_ext4-Supported-10b981?style=for-the-badge" alt="Filesystems"/>
  <img src="https://img.shields.io/badge/Signatures-200%2B-f59e0b?style=for-the-badge" alt="200+ Signatures"/>
  <img src="https://img.shields.io/badge/VSS-Shadow_Copy-fb7185?style=for-the-badge" alt="VSS"/>
  <img src="https://img.shields.io/badge/Languages-16-ec4899?style=for-the-badge" alt="16 Languages"/>
</p>

## Описание

**STORM RECOVERY** - современное, сверхбыстрое и оптимизированное настольное приложение на Rust для Windows в единой дизайн-системе **STORM AURORA FLUID**. Программа предназначена для глубокого восстановления удаленных файлов и папок на любых накопителях и файловых системах, включая системный диск **C: NVMe SSD Samsung SSD 990 PRO с активным NTFS TRIM (`DisableDeleteNotify = 0`)**. Вместо наивного чтения обнуленных кластеров движок объединяет **7 независимых слоев восстановления** (5 из которых полностью неуязвимы к TRIM) и высокоскоростной Aho-Corasick карвер для более чем 200 расширений с мгновенным пропуском нулевых страниц NVMe.

<details>
<summary><strong>Скриншоты интерфейса</strong></summary>

<p align="center">
  <img src="assets/screenshots/01_drives_trim.png" alt="Диски, телеметрия NVMe TRIM и 7-слойное сканирование STORM RECOVERY" width="900"/>
</p>
<p align="center">
  <img src="assets/screenshots/02_files_preview.png" alt="Найденные файлы, статус здоровья и Hex/TRIM инспектор" width="900"/>
</p>
<p align="center">
  <img src="assets/screenshots/03_trim_shield.png" alt="Защита от NVMe TRIM, теневые копии VSS и локальный сейф" width="900"/>
</p>
<p align="center">
  <img src="assets/screenshots/04_settings.png" alt="Настройки оформления, темы, акценты и шрифты" width="900"/>
</p>
<p align="center">
  <img src="assets/screenshots/05_guide.png" alt="Интерактивная визуальная инструкция STORM RECOVERY" width="900"/>
</p>

</details>

## Происхождение и форки

STORM RECOVERY является полностью оригинальной разработкой **STORM TEAM**, созданной с нуля на Rust с нативной оболочкой Windows (`tao` + `wry` WebView2). Архитектура интерфейса, 9 канонических тем, 13 акцентов, 11 встроенных шрифтов, системный трей, автообновление и единый установщик полностью соответствуют стандартам экосистемы **STORM**.

## Описание технологического стека

- **Нативный 7-слойный движок на Rust**: прямое секторно-выровненное чтение томов (`\\.\C:`, `\\.\PhysicalDriveN`, `.img`/`.dd`/`.raw`/`.vhd`), парсинг фрагментированного NTFS `$MFT` с USA fixup и декомпрессией LZNT1, проверка `$Bitmap`, сканер слэка каталогов `$I30`, чтение `$LogFile` и живого журнала изменений `USN Journal` (`FSCTL_READ_USN_JOURNAL`), поддержка FAT12/16/32, exFAT, ReFS и ext2/3/4.
- **Оптимизация для NVMe SSD и TRIM**: аппаратные `DeviceIoControl` запросы (`StorageDeviceProperty`, `StorageDeviceSeekPenaltyProperty`, `StorageDeviceTrimProperty`), мониторинг `DisableDeleteNotify` через реестр и `fsutil`, 128-битный быстрый пропуск нулевых страниц DZAT и аварийная пауза NTFS TRIM в один клик.
- **Сигнатурный карвер**: многосигнатурный поиск `aho-corasick` с базой более 210 расширений, структурными парсерами границ (`PNG`, `JPEG`, `PDF`, `ZIP/OOXML/EPUB/APK`, `RIFF WAV/AVI/WEBP`, `ISO BMFF MP4/MOV/HEIC/CR3`, `SQLite`, `7z`, `BMP`) и редактором пользовательских hex-правил.
- **Безопасность и оболочка Windows**: `tao` + `wry` (изолированный кэш WebView2), контроль перезаписи на тот же диск, сохранение структуры папок и проверка SHA-256 при восстановлении, атомарные сохранения настроек, системный трей с темным меню, 2-зеркальное автообновление (`STORM GAMES WORLD` и `GitHub`) и единый темный установщик **STORM INSTALLER**.

## Ключевые возможности

- **7 слоев восстановления для NVMe SSD (Samsung SSD 990 PRO, `DisableDeleteNotify = 0`)**:
  1. **Локальный сейф защиты (Deletion Shield)** - 100% неуязвим к TRIM;
  2. **Корзина Windows (`$I` v1/v2 + `$R` файлы и деревья папок)** - 100% неуязвим к TRIM;
  3. **Теневые копии томов (VSS)** - 100% неуязвим к TRIM;
  4. **Резидентные файлы NTFS `$MFT`** - данные прямо внутри записи MFT, 100% неуязвимы к TRIM;
  5. **`$LogFile`, слэк каталогов `$I30` и живой `$UsnJrnl`** - сохраняются после обнуления кластеров и повторного использования MFT;
  6. **Нерезидентные кластеры и глубокий карвинг 200+ расширений** - точная классификация `Отличное` / `Частичное` / `Перезаписан` / `TRIM-нули`;
  7. **Артефакты приложений и Windows Thumbcache** - Office/LibreOffice AutoRecover, VS Code/Notepad++ backups и миниатюры фото (`CMMM`).
- **Аварийная пауза NTFS TRIM и управление VSS**: переключение `DisableDeleteNotify` (`1`/`0`) и создание новых снимков VSS в один клик.
- **Живой предпросмотр и Hex/TRIM инспектор**: просмотр изображений, UTF-8/UTF-16 текста, энтропии Шеннона и красной подсветки обнуленных TRIM-блоков до восстановления.
- **Безопасное восстановление и сессии**: защита от записи поверх исходного диска, сохранение иерархии папок, выгрузка отчетов (`CSV`, `JSON`, `TXT`) и сохранение сессий сканирования (`.srscan.json`).
- **Единые настройки оформления с живым предпросмотром**: 9 канонических тем (`MIDNIGHT`, `NIGHT`, `DARK`, `DAY`, `FANTASY`, `CYBERPUNK`, `WARHAMMER 40K`, `ELEMENTAL`, `STORM`), 13 акцентов, 11 шрифтов (`Century Gothic` по умолчанию), автоопределение языка ОС и 16 языков с RTL (`ar`, `ur`).

## Поддерживаемые платформы и форматы

- **Операционная система**: Windows 10 / Windows 11 (64-bit, Microsoft Edge WebView2 Runtime).
- **Файловые системы и носители**: NTFS, ReFS, FAT12, FAT16, FAT32, exFAT, ext2, ext3, ext4, NVMe SSD, SATA SSD, HDD, USB, образы дисков (`.img`, `.dd`, `.raw`, `.bin`, `.vhd`).
- **Форматы файлов**: более 210 расширений (изображения и RAW, документы и книги, видео, аудио, архивы и образы, базы данных и почта, исходный код и исполняемые файлы, 3D, CAD, шрифты и ROM-файлы), плюс пользовательские бинарные сигнатуры.
- **Форматы поставки**: подписанный установщик `Setup.exe` и портативный архив `Portable.zip`.

## Установка и запуск

- **Стандартная установка**: скачайте `Setup.exe` со страницы релизов GitHub или STORM GAMES WORLD и запустите мастер установки. Путь по умолчанию: `C:\Program Files\STORM RECOVERY`. Поддерживается тихая установка `/S` и добавление пункта контекстного меню Проводника для дисков и папок.
- **Портативный режим**: распакуйте `Portable.zip` в любую папку и запустите `STORM RECOVERY.exe`. Все данные, кэш WebView2 и сейф защиты хранятся рядом с маркером `.portable` в папке `data/`.
- **Режим администратора**: для прямого чтения системного тома `\\.\C:`, `$MFT`, `$LogFile`, `$UsnJrnl`, VSS и управления TRIM нажмите кнопку перезапуска от администратора в шапке программы.

## Благодарности

- **Технологии и библиотеки**: Rust, `tao`, `wry`, `tokio`, `aho-corasick`, `serde`, `chrono`, `sha2`, `base64`, `image`, `windows-sys`, .NET Windows Forms и WebView2.
- **Стандарты файловых систем**: NTFS, ReFS, FAT12/16/32, exFAT, ext2/3/4, Windows VSS и NVMe TRIM/DZAT.
- **Дизайн-система и экосистема**: единый стандарт **STORM AURORA FLUID** и эталон **STORM LIMITS** от **STORM TEAM**.

## Локализация и описание на 16 языках

<details>
<summary>Deutsch</summary>

<div>

**Schnelles Rust-Tool zur Wiederherstellung geloeschter Dateien und Ordner inkl. NVMe SSD mit aktivem NTFS TRIM**

- 7-stufige Wiederherstellung (Loesch-Tresor, Papierkorb, VSS, NTFS MFT Resident, LogFile/I30/USN, 200+ Signaturen-Carver, App-Artefakte und Thumbcache)
- Direkte Unterstützung für Samsung SSD 990 PRO (`DisableDeleteNotify = 0`), NTFS, ReFS, FAT12/16/32, exFAT, ext2/3/4 und Disk-Images
- 9 Themen, 13 Akzente, 11 Schriftarten, 16 Sprachen inkl. RTL, Live-Vorschau, Hex/TRIM-Inspektor und STORM INSTALLER

Starten Sie `Setup.exe` oder entpacken Sie `Portable.zip` und starten Sie `STORM RECOVERY.exe`.

</div>

</details>

<details>
<summary>English</summary>

<div>

**Fast, optimized Rust desktop recovery suite for deleted files and folders, including NVMe SSDs with active NTFS TRIM**

- 7-layer recovery architecture (Deletion Shield vault, Recycle Bin `$I` v1/v2 + `$R`, VSS shadow copies, NTFS resident MFT, `$LogFile`/`$I30`/`$UsnJrnl`, 200+ signature Aho-Corasick carver with NVMe zero-skip, and App Artifacts / Thumbcache)
- Engineered for Samsung SSD 990 PRO (`DisableDeleteNotify = 0`), NTFS, ReFS, FAT12/16/32, exFAT, ext2/3/4, and raw disk images
- Live image/text/hex preview with red TRIM-zero highlighting, same-drive overwrite guard, 9 themes, 13 accents, 11 fonts, 16 languages with RTL, and dual-mirror updates

Run `Setup.exe` to install into `C:\Program Files\STORM RECOVERY` or extract `Portable.zip` and launch `STORM RECOVERY.exe`.

</div>

</details>

<details>
<summary>Español</summary>

<div>

**Programa rapido en Rust para recuperar archivos y carpetas eliminados, incluso en NVMe SSD con NTFS TRIM activo**

- Motor de 7 capas (boveda de proteccion, Papelera, VSS, MFT residente, LogFile/I30/USN, carver de 200+ firmas y artefactos/Thumbcache)
- Compatible con Samsung SSD 990 PRO (`DisableDeleteNotify = 0`), NTFS, ReFS, FAT, exFAT, ext2/3/4 e imagenes de disco
- Vista previa en vivo, inspector Hex/TRIM, 9 temas, 13 acentos, 11 fuentes y 16 idiomas con RTL

Ejecute `Setup.exe` o extraiga `Portable.zip` y abra `STORM RECOVERY.exe`.

</div>

</details>

<details>
<summary>Français</summary>

<div>

**Outil Rust rapide pour recuperer fichiers et dossiers supprimes, y compris sur NVMe SSD avec NTFS TRIM actif**

- Moteur 7 couches (coffre local, Corbeille, VSS, MFT resident, LogFile/I30/USN, carver 200+ signatures et artefacts/Thumbcache)
- Compatible Samsung SSD 990 PRO (`DisableDeleteNotify = 0`), NTFS, ReFS, FAT, exFAT, ext2/3/4 et images disque
- Apercu image/texte/hex, protection anti-ecrasement, 9 themes, 13 accents, 11 polices et 16 langues avec RTL

Lancez `Setup.exe` ou extrayez `Portable.zip` et executez `STORM RECOVERY.exe`.

</div>

</details>

<details>
<summary>Italiano</summary>

<div>

**Strumento Rust veloce per recuperare file e cartelle eliminati anche su NVMe SSD con NTFS TRIM attivo**

- Motore a 7 livelli (cassaforte locale, Cestino, VSS, MFT residente, LogFile/I30/USN, carver 200+ firme e artefatti/Thumbcache)
- Supporta Samsung SSD 990 PRO (`DisableDeleteNotify = 0`), NTFS, ReFS, FAT, exFAT, ext2/3/4 e immagini disco
- Anteprima immagine/testo/hex, 9 temi, 13 accenti, 11 caratteri e 16 lingue con RTL

Avvia `Setup.exe` oppure estrai `Portable.zip` e lancia `STORM RECOVERY.exe`.

</div>

</details>

<details>
<summary>Português (Brasil)</summary>

<div>

**Programa rapido em Rust para recuperar arquivos e pastas excluidos, inclusive em NVMe SSD com NTFS TRIM ativo**

- Motor de 7 camadas (cofre local, Lixeira, VSS, MFT residente, LogFile/I30/USN, carver de 200+ assinaturas e artefatos/Thumbcache)
- Suporte a Samsung SSD 990 PRO (`DisableDeleteNotify = 0`), NTFS, ReFS, FAT, exFAT, ext2/3/4 e imagens de disco
- Previa ao vivo, inspetor Hex/TRIM, 9 temas, 13 destaques, 11 fontes e 16 idiomas com RTL

Execute `Setup.exe` ou extraia `Portable.zip` e inicie `STORM RECOVERY.exe`.

</div>

</details>

<details>
<summary>Tiếng Việt</summary>

<div>

**Cong cu Rust toc do cao de khoi phuc tep va thu muc da xoa, ke ca NVMe SSD co NTFS TRIM dang bat**

- Kien truc 7 lop (ket bao ve, Thung rac, VSS, MFT thuong tru, LogFile/I30/USN, carver 200+ dinh dang va Thumbcache)
- Ho tro Samsung SSD 990 PRO (`DisableDeleteNotify = 0`), NTFS, ReFS, FAT, exFAT, ext2/3/4 va anh dia
- Xem truoc hinh/van ban/Hex, 9 chu de, 13 mau nhan, 11 phong chu va 16 ngon ngu co RTL

Chay `Setup.exe` hoac giai nen `Portable.zip` va mo `STORM RECOVERY.exe`.

</div>

</details>

<details>
<summary>Беларуская</summary>

<div>

**Хуткая праграма на Rust для аднаўлення выдаленых файлаў і папак, уключаючы дыскі NVMe SSD з актыўным NTFS TRIM**

- 7 слаёў аднаўлення (сейф абароны, Кошык, VSS, рэзідэнтны MFT, LogFile/I30/USN, карвер 200+ сігнатур і Thumbcache)
- Падтрымка Samsung SSD 990 PRO (`DisableDeleteNotify = 0`), NTFS, ReFS, FAT12/16/32, exFAT, ext2/3/4 і вобразаў дыскаў
- Прагляд фота/тэксту/Hex, 9 тэм, 13 акцэнтаў, 11 шрыфтоў і 16 моў з RTL

Запусціце `Setup.exe` або распакуйце `Portable.zip` і запусціце `STORM RECOVERY.exe`.

</div>

</details>

<details>
<summary>Русский</summary>

<div>

**Быстрая и мощная программа на Rust для восстановления удаленных файлов и папок, включая NVMe SSD с активным NTFS TRIM**

- 7 слоев восстановления (сейф защиты, Корзина `$I` v1/v2 + `$R`, снимки VSS, резидентные файлы NTFS MFT, `$LogFile`/`$I30`/`$UsnJrnl`, карвер 200+ сигнатур с быстрым пропуском нулей NVMe и артефакты/Thumbcache)
- Полная поддержка Samsung SSD 990 PRO (`DisableDeleteNotify = 0`), NTFS, ReFS, FAT12/16/32, exFAT, ext2/3/4 и образов дисков
- Живой предпросмотр, Hex/TRIM инспектор, защита от перезаписи, 9 тем, 13 акцентов, 11 шрифтов и 16 языков с RTL

Запустите `Setup.exe` для установки в `C:\Program Files\STORM RECOVERY` или распакуйте `Portable.zip` и запустите `STORM RECOVERY.exe`.

</div>

</details>

<details>
<summary>Українська</summary>

<div>

**Швидка програма на Rust для відновлення видалених файлів і папок, включно з NVMe SSD з активним NTFS TRIM**

- 7 шарів відновлення (сейф захисту, Кошик, VSS, резидентний MFT, LogFile/I30/USN, карвер 200+ сигнатур і Thumbcache)
- Підтримка Samsung SSD 990 PRO (`DisableDeleteNotify = 0`), NTFS, ReFS, FAT12/16/32, exFAT, ext2/3/4 і образів дисків
- Перегляд фото/тексту/Hex, 9 тем, 13 акцентів, 11 шрифтів і 16 мов із RTL

Запустіть `Setup.exe` або розпакуйте `Portable.zip` і запустіть `STORM RECOVERY.exe`.

</div>

</details>

<details>
<summary>اردو</summary>

<div dir="rtl">

**فعال NTFS TRIM کے ساتھ NVMe SSD سمیت حذف شدہ فائلوں اور فولڈرز کی بازیابی کے لیے تیز Rust پروگرام**

- 7 پرتوں پر مشتمل ریکوری انجن (سیف والٹ، ریسائیکل بن، VSS، MFT ریزیڈنٹ، LogFile/I30/USN، 200+ سگنیچر کارور اور تھمب کیش)
- Samsung SSD 990 PRO (`DisableDeleteNotify = 0`)، NTFS، ReFS، FAT، exFAT، ext2/3/4 کی مکمل حمایت
- لائیو پری ویو، Hex/TRIM انسپکٹر، 9 تھیمز، 13 رنگ اور 16 زبانیں مع RTL

`Setup.exe` چلائیں یا `Portable.zip` کھول کر `STORM RECOVERY.exe` شروع کریں۔

</div>

</details>

<details>
<summary>العربية</summary>

<div dir="rtl">

**برنامج سريع بلغة Rust لاستعادة الملفات والمجلدات المحذوفة بما في ذلك أقراص NVMe SSD مع تفعيل NTFS TRIM**

- محرك استعادة من 7 طبقات (خزنة الحماية، سلة المحذوفات، VSS، ملفات MFT المقيمة، LogFile/I30/USN، باحث أكثر من 200 توقيع، وThumbcache)
- دعم Samsung SSD 990 PRO (`DisableDeleteNotify = 0`) وNTFS وReFS وFAT وexFAT وext2/3/4
- معاينة فورية للصور والنصوص وHex/TRIM مع 9 سمات و13 لون تمييز و16 لغة مع RTL

شغل `Setup.exe` أو فك ضغط `Portable.zip` وشغل `STORM RECOVERY.exe`.

</div>

</details>

<details>
<summary>हिन्दी</summary>

<div>

**सक्रिय NTFS TRIM वाले NVMe SSD सहित हटाई गई फ़ाइलों और फ़ोल्डरों की रिकवरी के लिए तेज़ Rust प्रोग्राम**

- 7-स्तरीय रिकवरी इंजन (सुरक्षा वॉल्ट, रीसायकल बिन, VSS, MFT रेजिडेंट, LogFile/I30/USN, 200+ सिग्नेचर कार्वर और थम्बकैश)
- Samsung SSD 990 PRO (`DisableDeleteNotify = 0`), NTFS, ReFS, FAT, exFAT, ext2/3/4 समर्थन
- लाइव प्रीव्यू, Hex/TRIM इंस्पेक्टर, 9 थीम, 13 रंग और 16 भाषाएँ (RTL सहित)

`Setup.exe` चलाएँ या `Portable.zip` निकालकर `STORM RECOVERY.exe` प्रारंभ करें।

</div>

</details>

<details>
<summary>বাংলা</summary>

<div>

**সক্রিয় NTFS TRIM যুক্ত NVMe SSD সহ মুছে ফেলা ফাইল ও ফোল্ডার পুনরুদ্ধারের জন্য দ্রুত Rust প্রোগ্রাম**

- ৭-স্তরের পুনরুদ্ধার ইঞ্জিন (ভল্ট, রিসাইকেল বিন, VSS, MFT রেসিডেন্ট, LogFile/I30/USN, ২০০+ সিগনেচার কার্ভার এবং থাম্বক্যাশ)
- Samsung SSD 990 PRO (`DisableDeleteNotify = 0`), NTFS, ReFS, FAT, exFAT, ext2/3/4 সমর্থন
- লাইভ প্রিভিউ, Hex/TRIM ইন্সপেক্টর, ৯টি থিম, ১৩টি রঙ এবং ১৬টি ভাষা (RTL সহ)

`Setup.exe` চালান অথবা `Portable.zip` আনজিপ করে `STORM RECOVERY.exe` চালু করুন।

</div>

</details>

<details>
<summary>日本語</summary>

<div>

**NTFS TRIM 有効な NVMe SSD を含む削除済みファイル・フォルダを高精度に復元する Rust 製ツール**

- 7層復元エンジン (保護ボルト、ごみ箱、VSS、NTFS MFT レジデント、LogFile/I30/USN、200種類以上のシグネチャ検出、サムネイルキャッシュ)
- Samsung SSD 990 PRO (`DisableDeleteNotify = 0`)、NTFS、ReFS、FAT、exFAT、ext2/3/4、ディスクイメージ対応
- 画像/テキスト/Hex プレビュー、TRIM ゼロ強調、9テーマ、13アクセント、11フォント、16言語 (RTL対応)

`Setup.exe` を実行するか、`Portable.zip` を展開して `STORM RECOVERY.exe` を起動してください。

</div>

</details>

<details>
<summary>简体中文</summary>

<div>

**基于 Rust 的高速数据恢复工具，支持恢复启用 NTFS TRIM 的 NVMe SSD 及多文件系统上的已删除文件和文件夹**

- 7 层恢复架构 (本地防护保险库、回收站、VSS 卷影副本、NTFS MFT 常驻文件、LogFile/I30/USN、200+ 签名深度扫描及缩略图缓存)
- 针对 Samsung SSD 990 PRO (`DisableDeleteNotify = 0`)、NTFS、ReFS、FAT12/16/32、exFAT、ext2/3/4 及磁盘镜像优化
- 实时图片/文本/Hex 预览、TRIM 零块高亮、防覆盖保护、9 套主题、13 种强调色、11 款字体与 16 种语言 (含 RTL)

运行 `Setup.exe` 安装到 `C:\Program Files\STORM RECOVERY`，或解压 `Portable.zip` 并启动 `STORM RECOVERY.exe`。

</div>

</details>
