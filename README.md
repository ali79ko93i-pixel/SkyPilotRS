# SkyPilotRS v1.0

تطبيق ويندوز خفيف وسريع بلغة **Rust** يحاكي تجربة **OpenAI Skydive** (رؤية الشاشة الحية، التحكم بالماوس والكيبورد، الرسم والتأشير فوق التطبيقات، وإدخال الصوت أو النص)، مع إمكانية ربطه **بأي نموذج ذكاء اصطناعي**!

## المزايا الرئيسية
- **ربط بأي نموذج AI**:
  - `OpenAI Chat Completions` (يغطي **OpenAI**, **OpenRouter**, **Groq**, **Ollama**, **LM Studio**, **vLLM**، وأي `Base URL` مخصص).
  - `OpenAI Responses API` (لنماذج `GPT-5.4` / `GPT-6` مع التفكير والأدوات).
  - `Google Gemini API` (`gemini-3.5-flash-lite`, `gemini-3.8-flash`).
  - `Anthropic Messages API` (`2026-10-21` — `claude-haiku-5-5`, `claude-sonnet-5-6`, `claude-opus-5-6` مع دعم Prompt Caching).
- **أداء وسرعة عالية**:
  - التقاط شاشة عبر `windows-capture` (`DXGI` / `WGC`) مع كشف تغيّر الإطار (Frame Diff) حتى لا يُرسل إطار مطابق.
  - تصغير سريع `fast_image_resize` (AVX2) + ضغط JPEG نقي `jpeg-encoder` (`simd`) + ترميز `base64` (`simd`).
  - دمج الأوامر المتتابعة (`1–5` خطوات في طلب واحد) + نافذة تاريخ منزلقة (آخر صورتين فقط + ملخص نصي للأقدم).
  - عميل HTTP/2 دائم عبر `reqwest` + `rustls` بدون أي تبعيات C/CMake/LLVM.
- **طبقة شفافة فوق الشاشة (`Overlay`)**:
  - نافذة Win32 شفافة لا تخطف التركيز ولا تحجب النقرات (`WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE`).
  - مخفية عن التقاط الشاشة (`WDA_EXCLUDEFROMCAPTURE`) حتى لا يرى النموذج رسوماته الخاصة.
  - رسم دوائر، مستطيلات، أسهم، ونصوص عربية عبر **Direct2D + DirectWrite**.
- **تحكم وأمان فوري**:
  - `SendInput` مباشر مع `MOUSEEVENTF_VIRTUALDESK` (يدعم تعدد الشاشات والإحداثيات السالبة) و`DPI Per-Monitor V2`.
  - كتابة النصوص العربية عبر `KEYEVENTF_UNICODE` مع خيار اللصق الاحتياطي للنصوص الطويلة.
  - **تحريك الماوس الحقيقي** يوقف الوكيل مؤقتاً فوراً (`WH_MOUSE_LL` + `LLMHF_INJECTED`).
  - **`Esc × 2`** (خلال 400ms) يوقف الجلسة فوراً دون تعطيل زر `Esc` في التطبيقات الأخرى.
  - بوابة أمان تطلب تأكيدك قبل الحذف أو الإرسال أو الشراء أو اختصارات النظام الخطرة.
- **إدخال صوتي خفيف (اختياري)**:
  - تسجيل الميكروفون (`cpal` + `hound` بصيغة 16 kHz mono WAV في الذاكرة) وإرساله إلى Whisper/OpenAI لتحويل الكلام إلى نص (عربي/إنجليزي).

## البناء
المشروع مجهز للبناء التلقائي على **GitHub Actions (`windows-latest`)** عبر `.github/workflows/build.yml`.
بعد اكتمال البناء، ستجد ملف `SkyPilotRS.exe` داخل قسم **Artifacts**.
