use super::*;
use crate::core::models::SourceLanguage;

#[test]
fn catalog_pins_every_pack_file_and_covered_languages() {
    assert_eq!(PINNED_REVISION, "0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239");
    assert_eq!(PACKS.len(), 38);
    assert_eq!(
        VAD_FILE,
        TinyAsrFile {
            name: "silero_vad.onnx.gz",
            size: 1_936_861,
            sha256: "4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13",
        }
    );
    let mut ids = std::collections::BTreeSet::new();
    for pack in PACKS {
        assert!(ids.insert(pack.id), "duplicate pack id {}", pack.id);
        assert_eq!(pack.recognizer.name, format!("{}.tzf.gz", pack.id));
        assert!(pack.recognizer.size > 28_000_000);
        assert_eq!(pack.recognizer.sha256.len(), 64);
        assert_eq!(pack.vad, VAD_FILE);
        assert!(!pack.languages.is_empty());
        assert_eq!(
            pack.url("https://huggingface.co", &pack.recognizer),
            format!(
                "https://huggingface.co/TelegramMessenger/TinyASR/resolve/{PINNED_REVISION}/models/{}.tzf.gz",
                pack.id
            )
        );
    }

    let english = pack("en-es-it-pt").unwrap();
    assert_eq!(english.languages, &["en", "es", "it", "pt"]);
    assert_eq!(english.recognizer.size, 32_201_841);
    assert_eq!(
        english.recognizer.sha256,
        "7f2dcfcf16abd076769291aff538afa48ae08697c1ec69b90c7b9896f28b2e20"
    );
    let chinese = pack("zh").unwrap();
    assert_eq!(chinese.languages, &["zh-Hans", "zh-Hant"]);
    assert_eq!(chinese.recognizer.size, 37_248_428);
    assert_eq!(
        chinese.recognizer.sha256,
        "533cd1ccf30fc6f4e0308dfa81f80f0323bacc51a927c1850a24e7a8e176bb59"
    );
    let arabic = pack("ar").unwrap();
    assert!(arabic.languages.contains(&"ar-EG"));
    assert_eq!(arabic.recognizer.size, 31_288_180);
    assert_eq!(
        arabic.recognizer.sha256,
        "ab77dcb6a17fd2b4b0d0ecf1534f6b1147ab28dbabcd6e5a4c4340bdd5eeb4e3"
    );
    let nordic = pack("nl-sv-no-da-is-af").unwrap();
    assert!(nordic.languages.contains(&"no-Bokmål"));
    assert_eq!(nordic.recognizer.size, 38_278_216);
    assert_eq!(
        nordic.recognizer.sha256,
        "f3953e13b986071c11fc333ae6d9ca973fc0a67e9364fb5203e4ac7082e8d234"
    );
    let uzbek = pack("uz").unwrap();
    assert!(uzbek.languages.contains(&"uz-Latn"));
    assert_eq!(uzbek.recognizer.size, 34_192_838);
    assert_eq!(
        uzbek.recognizer.sha256,
        "28593eb4d94907077162a508c3953913e25ee1ae7e1c49888812e86e4a955546"
    );
}

#[test]
fn mapping_collapses_variants_and_never_offers_unmapped_or_automatic() {
    for source in [
        SourceLanguage::English,
        SourceLanguage::BritishEnglish,
        SourceLanguage::AmericanEnglish,
    ] {
        assert_eq!(
            mapping(source),
            Some(SourceLanguageMapping {
                pack_id: "en-es-it-pt",
                model_language: "en",
            })
        );
    }
    for source in [
        SourceLanguage::Spanish,
        SourceLanguage::LatinAmericanSpanish,
        SourceLanguage::EuropeanSpanish,
        SourceLanguage::MexicanSpanish,
    ] {
        assert_eq!(mapping(source).unwrap().model_language, "es");
        assert_eq!(mapping(source).unwrap().pack_id, "en-es-it-pt");
    }
    for source in [
        SourceLanguage::Portuguese,
        SourceLanguage::BrazilianPortuguese,
        SourceLanguage::EuropeanPortuguese,
    ] {
        assert_eq!(mapping(source).unwrap().model_language, "pt");
    }
    assert_eq!(
        mapping(SourceLanguage::Chinese),
        Some(SourceLanguageMapping {
            pack_id: "zh",
            model_language: "zh-Hans",
        })
    );
    assert_eq!(
        mapping(SourceLanguage::TraditionalChinese),
        Some(SourceLanguageMapping {
            pack_id: "zh",
            model_language: "zh-Hant",
        })
    );
    assert_eq!(
        mapping(SourceLanguage::ArabicEgypt),
        Some(SourceLanguageMapping {
            pack_id: "ar",
            model_language: "ar-EG",
        })
    );
    assert_eq!(
        mapping(SourceLanguage::ArabicUnitedArabEmirates)
            .unwrap()
            .model_language,
        "ar"
    );
    assert_eq!(
        mapping(SourceLanguage::Norwegian).unwrap().model_language,
        "no-Bokmål"
    );
    assert_eq!(
        mapping(SourceLanguage::Uzbek).unwrap().model_language,
        "uz-Latn"
    );
    assert_eq!(
        mapping(SourceLanguage::CentralKurdish)
            .unwrap()
            .model_language,
        "ku-Sorani"
    );
    assert_eq!(
        mapping(SourceLanguage::NorthernKurdish)
            .unwrap()
            .model_language,
        "ku-Kurmanji"
    );

    for source in [
        SourceLanguage::Automatic,
        SourceLanguage::Filipino,
        SourceLanguage::Shanghainese,
        SourceLanguage::ChineseEnglishMixed,
        SourceLanguage::Zulu,
    ] {
        assert_eq!(mapping(source), None, "{source:?}");
    }

    for (source, pack_id, model_language) in SOURCE_MAPPINGS {
        let pack = pack(pack_id).expect("mapped pack exists");
        assert!(
            pack.covers(model_language),
            "{source:?} maps to {pack_id}/{model_language} outside its covered languages"
        );
    }

    let sources = source_languages();
    assert_eq!(sources.len(), 84);
    assert!(!sources.contains(&SourceLanguage::Automatic));
    assert_eq!(
        sources,
        SOURCE_MAPPINGS
            .iter()
            .map(|(s, _, _)| *s)
            .collect::<Vec<_>>()
    );
}

#[test]
fn provider_capabilities_match_the_shared_catalog_contract() {
    use crate::core::models::TargetLanguage;
    use crate::core::services::provider::{ProviderKind, TextTranslation};
    let capabilities = ProviderKind::TinyAsr
        .capabilities_for_route(TextTranslation::FollowService, TargetLanguage::Original);
    assert_eq!(capabilities.source_languages, selectable_source_languages());
    assert!(capabilities
        .source_languages
        .contains(&SourceLanguage::Automatic));
    assert_eq!(
        capabilities.target_languages,
        vec![TargetLanguage::Original]
    );
    let translated = ProviderKind::TinyAsr
        .capabilities_for_route(TextTranslation::DeepL, TargetLanguage::English);
    assert!(!translated
        .source_languages
        .contains(&SourceLanguage::Automatic));
    assert!(translated
        .source_languages
        .iter()
        .all(|source| mapping(*source).is_some()));
}

#[test]
fn mapping_matches_the_shared_language_catalog_contract() {
    let contract: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../shared/provider-language-catalogs.json"
    ))
    .unwrap();
    let tiny = contract["tinyAsr"].as_object().unwrap();
    let contract_sources: Vec<SourceLanguage> = tiny["sourceLanguages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|code| {
            SourceLanguage::ALL
                .into_iter()
                .find(|source| source.raw_value() == code.as_str().unwrap())
                .unwrap()
        })
        .collect();
    assert_eq!(selectable_source_languages(), contract_sources);
    let wire = tiny["wireByCode"].as_object().unwrap();
    let packs = tiny["packByCode"].as_object().unwrap();
    assert_eq!(wire.len(), SOURCE_MAPPINGS.len());
    assert_eq!(packs.len(), SOURCE_MAPPINGS.len());
    for (source, pack_id, model_language) in SOURCE_MAPPINGS {
        let code = source.raw_value();
        assert_eq!(wire[code], *model_language);
        assert_eq!(packs[code], *pack_id);
    }
    assert_eq!(tiny["targetLanguages"], serde_json::json!([]));
}

#[test]
fn support_snapshot_starts_not_installed_and_revision_tracks_pack_state() {
    let mut cache = SupportCache::default();
    let initial = cache.snapshot();
    assert!(initial.available);
    assert_eq!(initial.revision, 0);
    assert_eq!(initial.languages.len(), 85);
    let automatic = initial
        .languages
        .iter()
        .find(|language| language.source_language == SourceLanguage::Automatic)
        .unwrap();
    assert_eq!(automatic.pack_id, LID_PACK_ID);
    assert_eq!(automatic.model_language, "auto");
    assert_eq!(automatic.pack_size_bytes, LID_FILE.size + VAD_FILE.size);
    assert!(!automatic.installed);
    for language in &initial.languages {
        assert_eq!(language.status, TinyAsrPackStatus::NotInstalled);
        assert!(!language.installed);
        assert!(!language.downloading);
    }
    let english = initial
        .languages
        .iter()
        .find(|language| language.source_language == SourceLanguage::English)
        .unwrap();
    assert_eq!(english.pack_id, "en-es-it-pt");
    assert_eq!(english.model_language, "en");
    assert_eq!(english.pack_size_bytes, 32_201_841 + 1_936_861);

    assert!(cache.set_status("zh", TinyAsrPackStatus::Installed));
    let installed = cache.snapshot();
    assert_eq!(installed.revision, 1);
    for source in [SourceLanguage::Chinese, SourceLanguage::TraditionalChinese] {
        let language = installed
            .languages
            .iter()
            .find(|language| language.source_language == source)
            .unwrap();
        assert_eq!(language.status, TinyAsrPackStatus::Installed);
        assert!(language.installed);
    }
    let untouched = installed
        .languages
        .iter()
        .find(|language| language.source_language == SourceLanguage::English)
        .unwrap();
    assert_eq!(untouched.status, TinyAsrPackStatus::NotInstalled);

    assert!(!cache.set_status("zh", TinyAsrPackStatus::Installed));
    assert_eq!(cache.snapshot().revision, 1);
    assert!(cache.set_status("en-es-it-pt", TinyAsrPackStatus::Downloading));
    let downloading = cache.snapshot();
    assert_eq!(downloading.revision, 2);
    let english = downloading
        .languages
        .iter()
        .find(|language| language.source_language == SourceLanguage::English)
        .unwrap();
    assert_eq!(english.status, TinyAsrPackStatus::Downloading);
    assert!(english.downloading);
    assert!(!cache.set_status("missing-pack", TinyAsrPackStatus::Installed));
    assert_eq!(cache.snapshot().revision, 2);
    assert!(cache.set_status(LID_PACK_ID, TinyAsrPackStatus::Installed));
    assert_eq!(cache.snapshot().revision, 3);
    let detection = cache
        .snapshot()
        .languages
        .into_iter()
        .find(|language| language.source_language == SourceLanguage::Automatic)
        .unwrap();
    assert!(detection.installed);
}

#[test]
fn repeated_initialization_keeps_the_global_manager_and_its_staging() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let root = first.path().join("models").join("tinyasr");
    initialize_packs(root.clone()).unwrap();
    let staging = root.join("staging").join("zh");
    std::fs::create_dir_all(&staging).unwrap();
    initialize_packs(second.path().join("models").join("tinyasr")).unwrap();
    assert!(staging.exists());
    assert_eq!(packs_manager().unwrap().storage_root(), root.as_path());
}

#[test]
fn missing_pack_is_refused_explicitly_and_unmapped_languages_are_not_offered() {
    assert_eq!(
        validate_source(SourceLanguage::English, true),
        Err("tinyasr_pack_not_installed".into())
    );
    assert_eq!(
        validate_source(SourceLanguage::Filipino, false),
        Err("tinyasr_language_unsupported".into())
    );
    assert_eq!(
        validate_source(SourceLanguage::Automatic, true),
        Err("tinyasr_pack_not_installed".into())
    );
    let idle = validate_source(SourceLanguage::English, false).unwrap();
    assert_eq!(idle.pack_id, "en-es-it-pt");
    assert_eq!(idle.status, TinyAsrPackStatus::NotInstalled);
    let automatic = validate_source(SourceLanguage::Automatic, false).unwrap();
    assert_eq!(automatic.pack_id, LID_PACK_ID);
    assert_eq!(automatic.status, TinyAsrPackStatus::NotInstalled);
}
