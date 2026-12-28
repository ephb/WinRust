//! The names of the protections, shared by the pages that switch them and by the question the elevated helper asks
//! before it lowers one (`confirm.rs`): both must call a setting by the same name.
use winrust_common::t;

pub(super) fn realtime() -> &'static str {
    t!("Защита в реальном времени", "Real-time protection", ja: "リアルタイム保護", pt: "Proteção em tempo real", zh: "实时保护", es: "Protección en tiempo real", de: "Echtzeitschutz", fr: "Protection en temps réel", tr: "Gerçek zamanlı koruma", tw: "即時保護", ko: "실시간 보호", uk: "Захист у реальному часі")
}

pub(super) fn cloud() -> &'static str {
    t!("Облачная защита", "Cloud-delivered protection", ja: "クラウド提供の保護", pt: "Proteção fornecida pela nuvem", zh: "云提供的保护", es: "Protección en la nube", de: "Cloudbasierter Schutz", fr: "Protection dans le cloud", tr: "Bulut tabanlı koruma", tw: "雲端提供的保護", ko: "클라우드 전송 보호", uk: "Хмарний захист")
}

pub(super) fn samples() -> &'static str {
    t!("Автоматическая отправка образцов", "Automatic sample submission", ja: "サンプルの自動送信", pt: "Envio automático de amostras", zh: "自动提交样本", es: "Envío automático de muestras", de: "Automatische Übermittlung von Beispielen", fr: "Envoi automatique d’échantillons", tr: "Otomatik örnek gönderimi", tw: "自動提交範例", ko: "자동 샘플 전송", uk: "Автоматичне надсилання зразків")
}

pub(super) fn behavior() -> &'static str {
    t!("Мониторинг поведения", "Behavior monitoring", ja: "動作監視", pt: "Monitoramento de comportamento", zh: "行为监控", es: "Supervisión de comportamiento", de: "Verhaltensüberwachung", fr: "Surveillance comportementale", tr: "Davranış izleme", tw: "行為監視", ko: "동작 모니터링", uk: "Моніторинг поведінки")
}

pub(super) fn downloads() -> &'static str {
    t!("Проверка загружаемых файлов", "Scan downloaded files (IOAV)", ja: "ダウンロード ファイルのスキャン", pt: "Verificar arquivos baixados", zh: "扫描下载的文件", es: "Examinar archivos descargados", de: "Downloads prüfen (IOAV)", fr: "Analyser les fichiers téléchargés", tr: "İndirilen dosyaları tara", tw: "掃描下載的檔案", ko: "다운로드한 파일 검사", uk: "Перевірка завантажуваних файлів")
}

pub(super) fn scripts() -> &'static str {
    t!("Проверка скриптов", "Script scanning", ja: "スクリプトのスキャン", pt: "Verificação de scripts", zh: "脚本扫描", es: "Análisis de scripts", de: "Skriptprüfung", fr: "Analyse des scripts", tr: "Betik taraması", tw: "指令碼掃描", ko: "스크립트 검사", uk: "Перевірка скриптів")
}

pub(super) fn folder_access() -> &'static str {
    t!("Контролируемый доступ к папкам", "Controlled folder access", ja: "コントロールされたフォルダー アクセス", pt: "Acesso controlado a pastas", zh: "受控文件夹访问", es: "Acceso controlado a carpetas", de: "Überwachter Ordnerzugriff", fr: "Accès contrôlé aux dossiers", tr: "Denetimli klasör erişimi", tw: "受控資料夾存取", ko: "제어된 폴더 액세스", uk: "Контрольований доступ до тек")
}

pub(super) fn domain() -> &'static str {
    t!("Сеть домена", "Domain network", ja: "ドメイン ネットワーク", pt: "Rede de domínio", zh: "域网络", es: "Red de dominio", de: "Domänennetzwerk", fr: "Réseau de domaine", tr: "Etki alanı ağı", tw: "網域網路", ko: "도메인 네트워크", uk: "Мережа домену")
}

pub(super) fn private() -> &'static str {
    t!("Частная сеть", "Private network", ja: "プライベート ネットワーク", pt: "Rede privada", zh: "专用网络", es: "Red privada", de: "Privates Netzwerk", fr: "Réseau privé", tr: "Özel ağ", tw: "私人網路", ko: "개인 네트워크", uk: "Приватна мережа")
}

pub(super) fn public() -> &'static str {
    t!("Общедоступная сеть", "Public network", ja: "パブリック ネットワーク", pt: "Rede pública", zh: "公用网络", es: "Red pública", de: "Öffentliches Netzwerk", fr: "Réseau public", tr: "Ortak ağ", tw: "公用網路", ko: "공용 네트워크", uk: "Загальнодоступна мережа")
}

pub(super) fn smartscreen() -> &'static str {
    t!("SmartScreen (приложения и файлы)", "SmartScreen (apps and files)", ja: "SmartScreen (アプリとファイル)", pt: "SmartScreen (aplicativos e arquivos)", zh: "SmartScreen（应用和文件）", es: "SmartScreen (aplicaciones y archivos)", de: "SmartScreen (Apps & Dateien)", fr: "SmartScreen (applications et fichiers)", tr: "SmartScreen (uygulamalar ve dosyalar)", tw: "SmartScreen（應用程式與檔案）", ko: "SmartScreen(앱 및 파일)", uk: "SmartScreen (програми та файли)")
}

pub(super) fn unwanted() -> &'static str {
    t!("Блокировка нежелательных приложений (PUA)", "Block potentially unwanted apps (PUA)", ja: "望ましくない可能性のあるアプリ (PUA)", pt: "Bloquear apps potencialmente indesejados (PUA)", zh: "阻止潜在不需要的应用 (PUA)", es: "Bloquear apps no deseadas (PUA)", de: "Unerwünschte Apps blockieren (PUA)", fr: "Bloquer les applications indésirables (PUA)", tr: "İstenmeyebilecek uygulamaları engelle (PUA)", tw: "封鎖潛在不需要的應用程式 (PUA)", ko: "사용자 동의 없이 설치되는 앱 차단(PUA)", uk: "Блокування потенційно небажаних програм (PUA)")
}

pub(super) fn memory() -> &'static str {
    t!("Целостность памяти", "Memory integrity", ja: "メモリ整合性", pt: "Integridade da memória", zh: "内存完整性", es: "Integridad de memoria", de: "Speicherintegrität", fr: "Intégrité de la mémoire", tr: "Bellek bütünlüğü", tw: "記憶體完整性", ko: "메모리 무결성", uk: "Цілісність пам'яті")
}

pub(super) fn firewall() -> &'static str {
    t!("Брандмауэр и защита сети", "Firewall & network protection", ja: "ファイアウォールとネットワーク保護", pt: "Firewall e proteção de rede", zh: "防火墙和网络保护", es: "Firewall y protección de red", de: "Firewall & Netzwerkschutz", fr: "Pare-feu et protection réseau", tr: "Güvenlik duvarı ve ağ koruması", tw: "防火牆與網路防護", ko: "방화벽 및 네트워크 보호", uk: "Брандмауер і захист мережі")
}
