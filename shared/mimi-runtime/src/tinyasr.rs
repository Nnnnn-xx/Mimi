//! Static TinyAsr Language Pack catalog, Source Language Mapping and support snapshot.
//! Catalog metadata is pinned to one upstream revision; nothing here fetches at runtime.

use crate::core::models::SourceLanguage;
use serde::Serialize;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

mod packs;
pub use packs::{
    CatalogFile, CatalogPack, InstalledPack, PackFileMetadata, PackManager, PackMetadata,
    TinyAsrPackEvent, DEFAULT_HOSTS, HF_MIRROR_HOST, HF_UPSTREAM_HOST,
};

pub const UPSTREAM_REPO: &str = "TelegramMessenger/TinyASR";
/// Fixed Hugging Face revision the Language Pack catalog is pinned to.
pub const PINNED_REVISION: &str = "0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239";
/// Shared language-identification model used by Automatic source recognition.
pub const LID_PACK_ID: &str = "tinylid";
/// TinyAsr consumes mono 16 kHz f32 audio.
pub const SAMPLE_RATE: u32 = tinyasr::SAMPLE_RATE;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TinyAsrFile {
    pub name: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TinyAsrPack {
    pub id: &'static str,
    pub languages: &'static [&'static str],
    pub recognizer: TinyAsrFile,
    pub vad: TinyAsrFile,
}

impl TinyAsrPack {
    pub fn covers(&self, language: &str) -> bool {
        self.languages
            .iter()
            .any(|candidate| candidate.eq_ignore_ascii_case(language))
    }

    pub const fn size_bytes(&self) -> u64 {
        self.recognizer.size + self.vad.size
    }

    pub fn url(&self, host: &str, file: &TinyAsrFile) -> String {
        pack_file_url(host, file.name)
    }
}

/// Single source of truth for pinned Language Pack file URLs.
pub(crate) fn pack_file_url(host: &str, file_name: &str) -> String {
    format!("{host}/{UPSTREAM_REPO}/resolve/{PINNED_REVISION}/models/{file_name}")
}

pub const VAD_FILE: TinyAsrFile = TinyAsrFile {
    name: "silero_vad.onnx.gz",
    size: 1936861,
    sha256: "4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13",
};

pub const LID_FILE: TinyAsrFile = TinyAsrFile {
    name: "tinylid.bin.gz",
    size: 3877996,
    sha256: "40237963d6012b31ac8a62a3efe887f0a1a1a07ed6dd99bf0b3e48b739029876",
};
const LID_PACK_SIZE: u64 = LID_FILE.size + VAD_FILE.size;

pub const PACKS: &[TinyAsrPack] = &[
    TinyAsrPack {
        id: "am",
        languages: &["am"],
        recognizer: TinyAsrFile {
            name: "am.tzf.gz",
            size: 36730123,
            sha256: "51a75b6df8bdc1b1d220015c5a9849499dfe63b8e1c59b7e9d4fa5777f6bb827",
        },
        vad: VAD_FILE,
    },
    TinyAsrPack {
        id: "ar",
        languages: &[
            "ar",
            "ar-EG",
            "ar-Levantine",
            "ar-Gulf",
            "ar-IQ",
            "ar-MA",
            "ar-DZ",
            "ar-TN",
            "ar-LY",
            "ar-SD",
            "ar-YE",
            "ar-MR",
        ],
        recognizer: TinyAsrFile {
            name: "ar.tzf.gz",
            size: 31288180,
            sha256: "ab77dcb6a17fd2b4b0d0ecf1534f6b1147ab28dbabcd6e5a4c4340bdd5eeb4e3",
        },
        vad: VAD_FILE,
    },
    TinyAsrPack {
        id: "be",
        languages: &["be"],
        recognizer: TinyAsrFile {
            name: "be.tzf.gz",
            size: 36771925,
            sha256: "550c75a2e67f7d9a8f9a294a30d174ea3d4e6823035ce7905581f034c406f744",
        },
        vad: VAD_FILE,
    },
    TinyAsrPack {
        id: "bg-sr-hr-bs-sl-mk",
        languages: &["bg", "sr", "sr_latn", "hr", "bs", "sl", "mk"],
        recognizer: TinyAsrFile {
            name: "bg-sr-hr-bs-sl-mk.tzf.gz",
            size: 36792910,
            sha256: "5a0818f88129b4ca15a6e5684901329a056661d9b8b8025d69ac8bb242d9d189",
        },
        vad: VAD_FILE,
    },
    TinyAsrPack {
        id: "bn",
        languages: &["bn"],
        recognizer: TinyAsrFile {
            name: "bn.tzf.gz",
            size: 35834382,
            sha256: "acf676cdf33b97072f83224a5af7af105f1a4d86d7e448b6a4afc5d387cba791",
        },
        vad: VAD_FILE,
    },
    TinyAsrPack {
        id: "el",
        languages: &["el"],
        recognizer: TinyAsrFile {
            name: "el.tzf.gz",
            size: 35845004,
            sha256: "d3f8672c1908d2bcc34c92ee33b32ea89deea0c0e94559b923d5b4a7f3cc2361",
        },
        vad: VAD_FILE,
    },
    TinyAsrPack {
        id: "en-es-it-pt",
        languages: &["en", "es", "it", "pt"],
        recognizer: TinyAsrFile {
            name: "en-es-it-pt.tzf.gz",
            size: 32201841,
            sha256: "7f2dcfcf16abd076769291aff538afa48ae08697c1ec69b90c7b9896f28b2e20",
        },
        vad: VAD_FILE,
    },
    TinyAsrPack {
        id: "en-fa",
        languages: &["en", "fa"],
        recognizer: TinyAsrFile {
            name: "en-fa.tzf.gz",
            size: 30111631,
            sha256: "026ec5da9f9eede7619f2c18e1fe2766a389dd6368f998572d2edc7cb9e36411",
        },
        vad: VAD_FILE,
    },
    TinyAsrPack {
        id: "en-km",
        languages: &["en", "km"],
        recognizer: TinyAsrFile {
            name: "en-km.tzf.gz",
            size: 30127841,
            sha256: "3c967ecf85208ef859f8610084df306b844f01a82f072aeda1413f960774d590",
        },
        vad: VAD_FILE,
    },
    TinyAsrPack {
        id: "en-ru-uk",
        languages: &["en", "ru", "uk"],
        recognizer: TinyAsrFile {
            name: "en-ru-uk.tzf.gz",
            size: 33400935,
            sha256: "5215d4e6c90b9c119f1267862d83833ba5b6ea9c28c5df4ebefe4265e26f2f53",
        },
        vad: VAD_FILE,
    },
    TinyAsrPack {
        id: "fa",
        languages: &["fa"],
        recognizer: TinyAsrFile {
            name: "fa.tzf.gz",
            size: 35815690,
            sha256: "88dce8f9af55e337f325834222808017fe5764a35e5a8ac52375b4779808e71f",
        },
        vad: VAD_FILE,
    },
    TinyAsrPack {
        id: "fr-de",
        languages: &["fr", "de"],
        recognizer: TinyAsrFile {
            name: "fr-de.tzf.gz",
            size: 32274593,
            sha256: "bad824503ae2250abab9004e36e863746e540209e01200a2294314e185a6b226",
        },
        vad: VAD_FILE,
    },
    TinyAsrPack {
        id: "gu-bn-pa-si-or-as",
        languages: &["gu", "bn", "pa", "si", "or", "as"],
        recognizer: TinyAsrFile {
            name: "gu-bn-pa-si-or-as.tzf.gz",
            size: 38290793,
            sha256: "5199fb8981ed019731d7baa1b078043607814b9c10ee76f0ef741a4583d9c83d",
        },
        vad: VAD_FILE,
    },
    TinyAsrPack {
        id: "he",
        languages: &["he"],
        recognizer: TinyAsrFile {
            name: "he.tzf.gz",
            size: 37799563,
            sha256: "dcda824d137c690816796803af6dfccaab82beb3a1d9387e446803b12aa2d365",
        },
        vad: VAD_FILE,
    },
    TinyAsrPack {
        id: "hi-mr-ur",
        languages: &["hi", "hi-Deva", "mr", "mr-Deva", "ur"],
        recognizer: TinyAsrFile {
            name: "hi-mr-ur.tzf.gz",
            size: 31845582,
            sha256: "e3e961db0dfb0fc7508b70015280a1e7aae97d5a458840ca08b7d475e59a94ed",
        },
        vad: VAD_FILE,
    },
    TinyAsrPack {
        id: "hu-fi-et",
        languages: &["hu", "fi", "et"],
        recognizer: TinyAsrFile {
            name: "hu-fi-et.tzf.gz",
            size: 37774766,
            sha256: "1a9748a89206e1dd0d34111d36e9c26e6ce81118da9258287601adcaaebca353",
        },
        vad: VAD_FILE,
    },
    TinyAsrPack {
        id: "id-ms",
        languages: &["id", "ms"],
        recognizer: TinyAsrFile {
            name: "id-ms.tzf.gz",
            size: 31307736,
            sha256: "5f4dc3a9a59b4ffbac3dfcef3cbd487c1859cb3967f38c1400e7a85230ae7eac",
        },
        vad: VAD_FILE,
    },
    TinyAsrPack {
        id: "ja",
        languages: &["ja", "ja-Hira", "ja-Kana"],
        recognizer: TinyAsrFile {
            name: "ja.tzf.gz",
            size: 38764152,
            sha256: "a45ae9ceefd835f445129186d305162ee40a2c7603b2c8bd762e4a51cbb303d7",
        },
        vad: VAD_FILE,
    },
    TinyAsrPack {
        id: "ka-hy",
        languages: &["ka", "hy"],
        recognizer: TinyAsrFile {
            name: "ka-hy.tzf.gz",
            size: 36813389,
            sha256: "28977ea8f4dae34968e1bc8f717dc8c34773fdbad97e5991c4fa369e22e5d73b",
        },
        vad: VAD_FILE,
    },
    TinyAsrPack {
        id: "kk-ky",
        languages: &["kk", "ky"],
        recognizer: TinyAsrFile {
            name: "kk-ky.tzf.gz",
            size: 37766858,
            sha256: "9af0bc3bb49824d7c5e02a9f81118b19d5d8984af75479a8ab18e8e0ccc7bd12",
        },
        vad: VAD_FILE,
    },
    TinyAsrPack {
        id: "ko",
        languages: &["ko"],
        recognizer: TinyAsrFile {
            name: "ko.tzf.gz",
            size: 37771646,
            sha256: "90628502ceb88b0d06f7d47a0d01f2a2c5be7ff5df940050c8a58837396a24f0",
        },
        vad: VAD_FILE,
    },
    TinyAsrPack {
        id: "ku",
        languages: &["ku-Kurmanji", "ku-Sorani"],
        recognizer: TinyAsrFile {
            name: "ku.tzf.gz",
            size: 36787158,
            sha256: "142e1985f19571e75761fecd7d40d27d67f6c21090e4245cdebbb28205b08ae8",
        },
        vad: VAD_FILE,
    },
    TinyAsrPack {
        id: "lt-lv",
        languages: &["lt", "lv"],
        recognizer: TinyAsrFile {
            name: "lt-lv.tzf.gz",
            size: 36807639,
            sha256: "908d833e27a77289c20ff114b9567e45836d33eb7b79af037df649906b7d6991",
        },
        vad: VAD_FILE,
    },
    TinyAsrPack {
        id: "mn",
        languages: &["mn"],
        recognizer: TinyAsrFile {
            name: "mn.tzf.gz",
            size: 36715471,
            sha256: "4ad0c074a4996f2e7de27a96504b5967fb53dc218b1c701c7c7b34d87f50f295",
        },
        vad: VAD_FILE,
    },
    TinyAsrPack {
        id: "my",
        languages: &["my"],
        recognizer: TinyAsrFile {
            name: "my.tzf.gz",
            size: 35838550,
            sha256: "d0deec7b8c745e5f66424c3b98e745d300b0c5f881372a040216dfcbdffda7ce",
        },
        vad: VAD_FILE,
    },
    TinyAsrPack {
        id: "nl-sv-no-da-is-af",
        languages: &["nl", "sv", "no-Bokmål", "no-Nynorsk", "da", "is", "af"],
        recognizer: TinyAsrFile {
            name: "nl-sv-no-da-is-af.tzf.gz",
            size: 38278216,
            sha256: "f3953e13b986071c11fc333ae6d9ca973fc0a67e9364fb5203e4ac7082e8d234",
        },
        vad: VAD_FILE,
    },
    TinyAsrPack {
        id: "pl-cs-sk",
        languages: &["pl", "cs", "sk"],
        recognizer: TinyAsrFile {
            name: "pl-cs-sk.tzf.gz",
            size: 31813763,
            sha256: "66ecf9a7b787e9dc77e8b1eb56357e38f309101ea8c531825b34961f8da891fd",
        },
        vad: VAD_FILE,
    },
    TinyAsrPack {
        id: "ro-sq",
        languages: &["ro", "sq"],
        recognizer: TinyAsrFile {
            name: "ro-sq.tzf.gz",
            size: 36809390,
            sha256: "3ded1e7a2330cf38ebabbf1521d90f91ab6f3c32fbf01be009910fc190546d91",
        },
        vad: VAD_FILE,
    },
    TinyAsrPack {
        id: "ta-te-kn-ml",
        languages: &["ta", "te", "kn", "ml"],
        recognizer: TinyAsrFile {
            name: "ta-te-kn-ml.tzf.gz",
            size: 38749394,
            sha256: "650a602c38c3472f0edc7aed79419fa059dc1b8887dc2e49e2333503add04853",
        },
        vad: VAD_FILE,
    },
    TinyAsrPack {
        id: "tg",
        languages: &["tg"],
        recognizer: TinyAsrFile {
            name: "tg.tzf.gz",
            size: 36742394,
            sha256: "362f72d70df36b7c7dfeb78b440165d2c3035468dcb39eed0997aa371ebe2f69",
        },
        vad: VAD_FILE,
    },
    TinyAsrPack {
        id: "th-lo",
        languages: &["th", "lo"],
        recognizer: TinyAsrFile {
            name: "th-lo.tzf.gz",
            size: 36804870,
            sha256: "0293cfe94a3a344c308365e348570427d6436f7bcc737da961d69eedc4c2b7d8",
        },
        vad: VAD_FILE,
    },
    TinyAsrPack {
        id: "tk",
        languages: &["tk"],
        recognizer: TinyAsrFile {
            name: "tk.tzf.gz",
            size: 36778359,
            sha256: "17c8a03f92f6a80f3d20536fea81b685b8fe801f7b2226c767cf0f27fb27c967",
        },
        vad: VAD_FILE,
    },
    TinyAsrPack {
        id: "tr-az",
        languages: &["tr", "az"],
        recognizer: TinyAsrFile {
            name: "tr-az.tzf.gz",
            size: 31313496,
            sha256: "8c24de3262e4615cb0734a32be7ebf9e48eaddf60d9a9bfd4f95d16bb0691a78",
        },
        vad: VAD_FILE,
    },
    TinyAsrPack {
        id: "tt-ba",
        languages: &["tt", "ba"],
        recognizer: TinyAsrFile {
            name: "tt-ba.tzf.gz",
            size: 37754681,
            sha256: "3417ec872ce7cd9fff0935534a01d788d05b66d5c3e1b6c84f2b46d020442052",
        },
        vad: VAD_FILE,
    },
    TinyAsrPack {
        id: "uz",
        languages: &["en", "uz-Latn", "uz-Latin-Russian", "uz-Cyrl"],
        recognizer: TinyAsrFile {
            name: "uz.tzf.gz",
            size: 34192838,
            sha256: "28593eb4d94907077162a508c3953913e25ee1ae7e1c49888812e86e4a955546",
        },
        vad: VAD_FILE,
    },
    TinyAsrPack {
        id: "vi",
        languages: &["vi"],
        recognizer: TinyAsrFile {
            name: "vi.tzf.gz",
            size: 36794068,
            sha256: "57435cb0ccc03aabd571b15fe550dcb5474f7abc75d4e7f541aaa7d5cf6d25fe",
        },
        vad: VAD_FILE,
    },
    TinyAsrPack {
        id: "yue",
        languages: &["yue"],
        recognizer: TinyAsrFile {
            name: "yue.tzf.gz",
            size: 39728127,
            sha256: "8e7cce5aed5c546930259bb7f0eb5073b72194c2a403775b5b30e00c32fec29e",
        },
        vad: VAD_FILE,
    },
    TinyAsrPack {
        id: "zh",
        languages: &["zh-Hans", "zh-Hant"],
        recognizer: TinyAsrFile {
            name: "zh.tzf.gz",
            size: 37248428,
            sha256: "533cd1ccf30fc6f4e0308dfa81f80f0323bacc51a927c1850a24e7a8e176bb59",
        },
        vad: VAD_FILE,
    },
];

pub fn pack(id: &str) -> Option<&'static TinyAsrPack> {
    PACKS.iter().find(|pack| pack.id == id)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceLanguageMapping {
    pub pack_id: &'static str,
    pub model_language: &'static str,
}

/// Every offered Source Language, its Language Pack and the tinyasr model language code.
pub const SOURCE_MAPPINGS: &[(SourceLanguage, &str, &str)] = &[
    (SourceLanguage::Chinese, "zh", "zh-Hans"),
    (SourceLanguage::English, "en-es-it-pt", "en"),
    (SourceLanguage::Japanese, "ja", "ja"),
    (SourceLanguage::Korean, "ko", "ko"),
    (SourceLanguage::Vietnamese, "vi", "vi"),
    (SourceLanguage::Thai, "th-lo", "th"),
    (SourceLanguage::Indonesian, "id-ms", "id"),
    (SourceLanguage::Malay, "id-ms", "ms"),
    (SourceLanguage::Hindi, "hi-mr-ur", "hi"),
    (SourceLanguage::Arabic, "ar", "ar"),
    (SourceLanguage::French, "fr-de", "fr"),
    (SourceLanguage::German, "fr-de", "de"),
    (SourceLanguage::Spanish, "en-es-it-pt", "es"),
    (SourceLanguage::Portuguese, "en-es-it-pt", "pt"),
    (SourceLanguage::Russian, "en-ru-uk", "ru"),
    (SourceLanguage::Italian, "en-es-it-pt", "it"),
    (SourceLanguage::Dutch, "nl-sv-no-da-is-af", "nl"),
    (SourceLanguage::Swedish, "nl-sv-no-da-is-af", "sv"),
    (SourceLanguage::Danish, "nl-sv-no-da-is-af", "da"),
    (SourceLanguage::Finnish, "hu-fi-et", "fi"),
    (SourceLanguage::Norwegian, "nl-sv-no-da-is-af", "no-Bokmål"),
    (SourceLanguage::Greek, "el", "el"),
    (SourceLanguage::Polish, "pl-cs-sk", "pl"),
    (SourceLanguage::Czech, "pl-cs-sk", "cs"),
    (SourceLanguage::Hungarian, "hu-fi-et", "hu"),
    (SourceLanguage::Romanian, "ro-sq", "ro"),
    (SourceLanguage::Bulgarian, "bg-sr-hr-bs-sl-mk", "bg"),
    (SourceLanguage::Croatian, "bg-sr-hr-bs-sl-mk", "hr"),
    (SourceLanguage::Slovak, "pl-cs-sk", "sk"),
    (SourceLanguage::Afrikaans, "nl-sv-no-da-is-af", "af"),
    (SourceLanguage::Amharic, "am", "am"),
    (SourceLanguage::ArabicUnitedArabEmirates, "ar", "ar"),
    (SourceLanguage::ArabicEgypt, "ar", "ar-EG"),
    (SourceLanguage::ArabicSaudiArabia, "ar", "ar"),
    (SourceLanguage::Assamese, "gu-bn-pa-si-or-as", "as"),
    (SourceLanguage::Azerbaijani, "tr-az", "az"),
    (SourceLanguage::Bashkir, "tt-ba", "ba"),
    (SourceLanguage::Belarusian, "be", "be"),
    (SourceLanguage::Bangla, "bn", "bn"),
    (SourceLanguage::Bosnian, "bg-sr-hr-bs-sl-mk", "bs"),
    (SourceLanguage::CentralKurdish, "ku", "ku-Sorani"),
    (SourceLanguage::BritishEnglish, "en-es-it-pt", "en"),
    (SourceLanguage::AmericanEnglish, "en-es-it-pt", "en"),
    (SourceLanguage::LatinAmericanSpanish, "en-es-it-pt", "es"),
    (SourceLanguage::EuropeanSpanish, "en-es-it-pt", "es"),
    (SourceLanguage::MexicanSpanish, "en-es-it-pt", "es"),
    (SourceLanguage::Estonian, "hu-fi-et", "et"),
    (SourceLanguage::Persian, "fa", "fa"),
    (SourceLanguage::Gujarati, "gu-bn-pa-si-or-as", "gu"),
    (SourceLanguage::Hebrew, "he", "he"),
    (SourceLanguage::Armenian, "ka-hy", "hy"),
    (SourceLanguage::Icelandic, "nl-sv-no-da-is-af", "is"),
    (SourceLanguage::Georgian, "ka-hy", "ka"),
    (SourceLanguage::Kazakh, "kk-ky", "kk"),
    (SourceLanguage::Khmer, "en-km", "km"),
    (SourceLanguage::NorthernKurdish, "ku", "ku-Kurmanji"),
    (SourceLanguage::Kannada, "ta-te-kn-ml", "kn"),
    (SourceLanguage::Kyrgyz, "kk-ky", "ky"),
    (SourceLanguage::Lao, "th-lo", "lo"),
    (SourceLanguage::Lithuanian, "lt-lv", "lt"),
    (SourceLanguage::Latvian, "lt-lv", "lv"),
    (SourceLanguage::Macedonian, "bg-sr-hr-bs-sl-mk", "mk"),
    (SourceLanguage::Malayalam, "ta-te-kn-ml", "ml"),
    (SourceLanguage::Mongolian, "mn", "mn"),
    (SourceLanguage::Marathi, "hi-mr-ur", "mr"),
    (SourceLanguage::Burmese, "my", "my"),
    (SourceLanguage::Punjabi, "gu-bn-pa-si-or-as", "pa"),
    (SourceLanguage::BrazilianPortuguese, "en-es-it-pt", "pt"),
    (SourceLanguage::EuropeanPortuguese, "en-es-it-pt", "pt"),
    (SourceLanguage::Sinhala, "gu-bn-pa-si-or-as", "si"),
    (SourceLanguage::Slovenian, "bg-sr-hr-bs-sl-mk", "sl"),
    (SourceLanguage::Albanian, "ro-sq", "sq"),
    (SourceLanguage::Serbian, "bg-sr-hr-bs-sl-mk", "sr"),
    (SourceLanguage::Tamil, "ta-te-kn-ml", "ta"),
    (SourceLanguage::Telugu, "ta-te-kn-ml", "te"),
    (SourceLanguage::Tajik, "tg", "tg"),
    (SourceLanguage::Turkmen, "tk", "tk"),
    (SourceLanguage::Turkish, "tr-az", "tr"),
    (SourceLanguage::Tatar, "tt-ba", "tt"),
    (SourceLanguage::Ukrainian, "en-ru-uk", "uk"),
    (SourceLanguage::Urdu, "hi-mr-ur", "ur"),
    (SourceLanguage::Uzbek, "uz", "uz-Latn"),
    (SourceLanguage::Cantonese, "yue", "yue"),
    (SourceLanguage::TraditionalChinese, "zh", "zh-Hant"),
];

pub fn mapping(source: SourceLanguage) -> Option<SourceLanguageMapping> {
    SOURCE_MAPPINGS
        .iter()
        .find(|(candidate, _, _)| *candidate == source)
        .map(|(_, pack_id, model_language)| SourceLanguageMapping {
            pack_id,
            model_language,
        })
}

/// Offered Source Languages in the shared registry order; automatic detection is never included.
pub fn source_languages() -> Vec<SourceLanguage> {
    SourceLanguage::ALL
        .into_iter()
        .filter(|source| mapping(*source).is_some())
        .collect()
}

/// Source Languages selectable for TinyAsr, including Automatic detection.
pub fn selectable_source_languages() -> Vec<SourceLanguage> {
    let mut languages = vec![SourceLanguage::Automatic];
    languages.extend(source_languages());
    languages
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TinyAsrPackStatus {
    #[default]
    NotInstalled,
    Downloading,
    Installed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TinyAsrLanguage {
    pub source_language: SourceLanguage,
    pub pack_id: String,
    pub model_language: String,
    pub pack_size_bytes: u64,
    pub status: TinyAsrPackStatus,
    pub installed: bool,
    pub downloading: bool,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TinyAsrSupport {
    pub available: bool,
    pub revision: u64,
    pub languages: Vec<TinyAsrLanguage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_directory: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_model_directory: Option<String>,
}

impl Default for TinyAsrSupport {
    fn default() -> Self {
        Self {
            available: true,
            revision: 0,
            languages: Vec::new(),
            model_directory: None,
            default_model_directory: None,
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct PackRuntime {
    pub(super) status: TinyAsrPackStatus,
    pub(super) downloaded_bytes: u64,
    pub(super) total_bytes: u64,
    pub(super) host: Option<String>,
    pub(super) error: Option<String>,
}

impl PackRuntime {
    pub(super) fn downloading(total_bytes: u64) -> Self {
        Self {
            status: TinyAsrPackStatus::Downloading,
            downloaded_bytes: 0,
            total_bytes,
            host: None,
            error: None,
        }
    }

    pub(super) fn installed(host: Option<String>) -> Self {
        Self {
            status: TinyAsrPackStatus::Installed,
            downloaded_bytes: 0,
            total_bytes: 0,
            host,
            error: None,
        }
    }
}

#[derive(Default)]
struct SupportCache {
    runtimes: std::collections::BTreeMap<&'static str, PackRuntime>,
    revision: u64,
}

impl SupportCache {
    fn snapshot(&self) -> TinyAsrSupport {
        self.snapshot_with_lid_size(LID_PACK_SIZE)
    }

    pub(super) fn snapshot_with_lid_size(&self, lid_size: u64) -> TinyAsrSupport {
        let mut languages = Vec::with_capacity(SOURCE_MAPPINGS.len() + 1);
        let detection = self.runtimes.get(LID_PACK_ID).cloned().unwrap_or_default();
        languages.push(TinyAsrLanguage {
            source_language: SourceLanguage::Automatic,
            pack_id: LID_PACK_ID.to_owned(),
            model_language: "auto".to_owned(),
            pack_size_bytes: lid_size,
            status: detection.status,
            installed: detection.status == TinyAsrPackStatus::Installed,
            downloading: detection.status == TinyAsrPackStatus::Downloading,
            downloaded_bytes: detection.downloaded_bytes,
            total_bytes: if detection.total_bytes == 0
                && detection.status == TinyAsrPackStatus::Downloading
            {
                lid_size
            } else {
                detection.total_bytes
            },
            host: detection.host,
            error: detection.error,
        });
        languages.extend(
            SOURCE_MAPPINGS
                .iter()
                .map(|(source, pack_id, model_language)| {
                    let pack =
                        pack(pack_id).expect("catalog mapping must reference a catalog pack");
                    let runtime = self.runtimes.get(pack_id).cloned().unwrap_or_default();
                    let status = runtime.status;
                    TinyAsrLanguage {
                        source_language: *source,
                        pack_id: (*pack_id).to_string(),
                        model_language: (*model_language).to_string(),
                        pack_size_bytes: pack.size_bytes(),
                        status,
                        installed: status == TinyAsrPackStatus::Installed,
                        downloading: status == TinyAsrPackStatus::Downloading,
                        downloaded_bytes: runtime.downloaded_bytes,
                        total_bytes: if runtime.total_bytes == 0
                            && status == TinyAsrPackStatus::Downloading
                        {
                            pack.size_bytes()
                        } else {
                            runtime.total_bytes
                        },
                        host: runtime.host,
                        error: runtime.error,
                    }
                }),
        );
        TinyAsrSupport {
            available: true,
            revision: self.revision,
            languages,
            model_directory: None,
            default_model_directory: None,
        }
    }

    fn runtime(&self, pack_id: &str) -> PackRuntime {
        self.runtimes.get(pack_id).cloned().unwrap_or_default()
    }

    fn set_runtime(&mut self, pack_id: &str, runtime: PackRuntime) -> bool {
        let key = if pack_id == LID_PACK_ID {
            LID_PACK_ID
        } else {
            let Some(pack) = pack(pack_id) else {
                return false;
            };
            pack.id
        };
        let previous = self.runtimes.get(key).cloned().unwrap_or_default();
        let changed = previous != runtime;
        if !changed {
            return false;
        }
        let status_changed = previous.status != runtime.status;
        self.runtimes.insert(key, runtime);
        if status_changed {
            self.revision = self.revision.wrapping_add(1);
        }
        changed
    }

    fn set_status(&mut self, pack_id: &str, status: TinyAsrPackStatus) -> bool {
        let runtime = self.runtime(pack_id);
        let next = if runtime.status == status {
            runtime
        } else {
            PackRuntime {
                status,
                ..Default::default()
            }
        };
        self.set_runtime(pack_id, next)
    }
}

static FALLBACK: OnceLock<Mutex<SupportCache>> = OnceLock::new();

fn fallback_cache() -> &'static Mutex<SupportCache> {
    FALLBACK.get_or_init(Default::default)
}

/// Inject the host storage root (`models/tinyasr/`) and enable the shared pack manager.
/// Idempotent and serialized so only the global manager cleans stale staging.
pub fn initialize_packs(storage_root: PathBuf) -> Result<(), String> {
    let _guard = PACKS_INIT
        .lock()
        .map_err(|_| "tinyasr_pack_storage_unavailable".to_string())?;
    let slot = PACKS_MANAGER.get_or_init(|| std::sync::RwLock::new(None));
    if slot
        .read()
        .map_err(|_| "tinyasr_pack_storage_unavailable".to_string())?
        .is_some()
    {
        return Ok(());
    }
    let manager = PackManager::new(storage_root);
    *slot
        .write()
        .map_err(|_| "tinyasr_pack_storage_unavailable".to_string())? =
        Some(std::sync::Arc::new(manager));
    Ok(())
}

/// Replace the global Pack Manager with one rooted at `storage_root`.
/// Refuses while a download is active; keeps support revisions monotonic.
pub fn reconfigure_packs(storage_root: PathBuf) -> Result<(), String> {
    let _guard = PACKS_INIT
        .lock()
        .map_err(|_| "tinyasr_pack_storage_unavailable".to_string())?;
    let slot = PACKS_MANAGER.get_or_init(|| std::sync::RwLock::new(None));
    let previous_manager = slot
        .read()
        .map_err(|_| "tinyasr_pack_storage_unavailable".to_string())?
        .clone();
    let previous_revision = if let Some(manager) = previous_manager.as_ref() {
        manager.retire_for_reconfigure()?;
        manager.cached_with_revision().1
    } else {
        0
    };
    let manager = PackManager::new(storage_root);
    manager.ensure_revision_floor(previous_revision.saturating_add(1));
    let mut manager_slot = slot
        .write()
        .map_err(|_| "tinyasr_pack_storage_unavailable".to_string())?;
    *manager_slot = Some(std::sync::Arc::new(manager));
    Ok(())
}

pub fn packs_manager() -> Option<std::sync::Arc<PackManager>> {
    PACKS_MANAGER
        .get()
        .and_then(|slot| slot.read().ok().and_then(|slot| slot.clone()))
}

static PACKS_MANAGER: OnceLock<std::sync::RwLock<Option<std::sync::Arc<PackManager>>>> =
    OnceLock::new();
static PACKS_INIT: Mutex<()> = Mutex::new(());

/// Complete support state and its revision, read under one lock.
pub fn cached_with_revision() -> (TinyAsrSupport, u64) {
    if let Some(manager) = packs_manager() {
        return manager.cached_with_revision();
    }
    let cache = fallback_cache().lock().unwrap();
    let support = cache.snapshot();
    let revision = support.revision;
    (support, revision)
}

pub fn snapshot() -> TinyAsrSupport {
    if let Some(manager) = packs_manager() {
        return manager.snapshot();
    }
    fallback_cache().lock().unwrap().snapshot()
}

/// Record a pack state transition. The support revision changes only when the state changes.
pub fn record_pack_status(pack_id: &str, status: TinyAsrPackStatus) -> bool {
    if let Some(manager) = packs_manager() {
        return manager.record_status(pack_id, status);
    }
    fallback_cache().lock().unwrap().set_status(pack_id, status)
}

/// Explicit user download of the Language Pack for a Source Language.
pub async fn prepare_source(
    source: SourceLanguage,
    network: crate::clients::transport::provider_network::ProviderNetwork,
) -> Result<TinyAsrSupport, String> {
    let manager = packs_manager().ok_or_else(|| "tinyasr_pack_storage_unavailable".to_string())?;
    manager.prepare_source(source, network).await
}

/// Cancel the in-flight download for a pack and wait for temporary-file cleanup.
pub async fn cancel_pack_download(pack_id: &str) -> Result<TinyAsrSupport, String> {
    let manager = packs_manager().ok_or_else(|| "tinyasr_pack_storage_unavailable".to_string())?;
    manager.cancel(pack_id).await
}

/// Delete an installed pack and return its Pack Status to not installed.
pub fn delete_pack(pack_id: &str) -> Result<TinyAsrSupport, String> {
    let manager = packs_manager().ok_or_else(|| "tinyasr_pack_storage_unavailable".to_string())?;
    manager.delete(pack_id)
}

/// Validate an explicit Source Language against the catalog and Pack Status.
/// Missing packs are reported as an explicit refusal; nothing is downloaded here.
pub fn validate_source(
    source: SourceLanguage,
    installed_required: bool,
) -> Result<TinyAsrLanguage, String> {
    let support = snapshot();
    if installed_required && source == SourceLanguage::Automatic {
        let has_installed_language = support.languages.iter().any(|language| {
            language.source_language != SourceLanguage::Automatic
                && language.status == TinyAsrPackStatus::Installed
        });
        if !has_installed_language {
            let downloading = support.languages.iter().any(|language| {
                language.source_language != SourceLanguage::Automatic
                    && language.status == TinyAsrPackStatus::Downloading
            });
            return Err(if downloading {
                "tinyasr_pack_downloading"
            } else {
                "tinyasr_pack_not_installed"
            }
            .into());
        }
    }
    let language = support
        .languages
        .into_iter()
        .find(|language| language.source_language == source)
        .ok_or_else(|| "tinyasr_language_unsupported".to_string())?;
    if installed_required {
        match language.status {
            TinyAsrPackStatus::Installed => {}
            TinyAsrPackStatus::Downloading => return Err("tinyasr_pack_downloading".into()),
            TinyAsrPackStatus::NotInstalled => return Err("tinyasr_pack_not_installed".into()),
        }
    }
    Ok(language)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod pack_tests;
