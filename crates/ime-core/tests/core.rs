//! 内核单元测试（不依赖磁盘上的词典文件）。

use ime_core::decoder::normalize_key;
use ime_core::format::RawEntry;
use ime_core::lexicon::{Lexicon, WordEntry};

fn mini_lexicon() -> Lexicon {
    // Lexicon::build 会按字典序重排音节，这里先排好再取 id。
    let mut syllables: Vec<String> = ["ni", "hao", "shi", "xian", "xi", "an", "le", "de"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    syllables.sort();
    let syl = |s: &str| syllables.iter().position(|x| x == s).unwrap() as u16;
    let mut entries = Vec::new();
    let mut add = |word: &str, py: &[&str], log_freq: f32| {
        entries.push(WordEntry {
            word: word.to_string(),
            pinyin: py.iter().map(|s| syl(s)).collect(),
            log_freq,
        });
    };
    add("你", &["ni"], -5.0);
    add("好", &["hao"], -5.5);
    add("你好", &["ni", "hao"], -6.0);
    add("是", &["shi"], -4.5);
    add("先", &["xian"], -6.5);
    add("西安", &["xi", "an"], -8.0);
    add("西", &["xi"], -7.0);
    add("安", &["an"], -7.0);
    add("了", &["le"], -5.0);
    add("的", &["de"], -4.8);
    Lexicon::build(syllables, entries)
}

#[test]
fn normalizes_keys() {
    assert_eq!(normalize_key("Ni'Hao 123"), "nihao");
    assert_eq!(normalize_key("lv"), "lv");
    assert_eq!(normalize_key("lü"), "lv");
    assert_eq!(normalize_key("  nihao  "), "nihao");
}

#[test]
fn full_pinyin_prefers_word_over_single_chars() {
    let lex = mini_lexicon();
    let cands = lex.decode("nihao", &|_| 0.0, 5);
    assert_eq!(cands[0].text, "你好");
    assert!(cands[0].answers_key);
    assert!(cands[0].trusted_dictionary_hit);
}

#[test]
fn ambiguous_key_offers_both_readings() {
    let lex = mini_lexicon();
    let cands = lex.decode("xian", &|_| 0.0, 9);
    let texts: Vec<&str> = cands.iter().map(|c| c.text.as_str()).collect();
    assert!(texts.contains(&"先"), "候选：{texts:?}");
    assert!(texts.contains(&"西安"), "候选：{texts:?}");
}

#[test]
fn partial_tail_predicts_characters() {
    let lex = mini_lexicon();
    let cands = lex.decode("nih", &|_| 0.0, 5);
    assert!(!cands.is_empty());
    assert_eq!(cands[0].text, "你好");
    assert!(!cands[0].answers_key, "没打完的音节属于补全，不算覆盖整键");
}

#[test]
fn user_learning_boosts_word() {
    let lex = mini_lexicon();
    let before = lex.decode("xian", &|_| 0.0, 5);
    assert_ne!(before[0].text, "西安");
    let after = lex.decode("xian", &|w| if w == "西安" { 6.0 } else { 0.0 }, 5);
    assert_eq!(after[0].text, "西安");
}

#[test]
fn empty_and_garbage_keys() {
    let lex = mini_lexicon();
    assert!(lex.decode("", &|_| 0.0, 5).is_empty());
    assert!(lex.decode("zzz", &|_| 0.0, 5).is_empty());
}

#[test]
fn binary_format_roundtrip() {
    let dir = std::env::temp_dir().join("ime-core-test");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("lex.bin");
    let syllables: Vec<String> = ["hao", "ni"].iter().map(|s| s.to_string()).collect();
    let entries = vec![
        RawEntry { word: "你".into(), pinyin: vec!["ni".into()], log_freq: -5.0 },
        RawEntry { word: "你好".into(), pinyin: vec!["ni".into(), "hao".into()], log_freq: -6.0 },
    ];
    ime_core::format::write_lexicon(&path, &syllables, &entries).unwrap();
    let lex = ime_core::format::read_lexicon(&path).unwrap();
    assert_eq!(lex.entries.len(), 2);
    assert!(lex.keys.contains_key("nihao"));
    assert!(lex.can_segment("nihao"));
    assert!(!lex.can_segment("nih"));
    assert_eq!(lex.longest_segmented_prefix("nih"), 2);
}

/// 带模糊音/简拼素材的小词典。
fn rich_lexicon() -> Lexicon {
    let mut syllables: Vec<String> = [
        "ni", "hao", "li", "shi", "si", "zhong", "guo", "ren", "min", "zou", "zhou", "jin",
        "jing", "lv", "nv", "an", "xian", "xi",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    syllables.sort();
    let syl = |s: &str| syllables.iter().position(|x| x == s).unwrap() as u16;
    let mut entries = Vec::new();
    let mut add = |word: &str, py: &[&str], log_freq: f32| {
        entries.push(WordEntry {
            word: word.to_string(),
            pinyin: py.iter().map(|s| syl(s)).collect(),
            log_freq,
        });
    };
    add("你", &["ni"], -5.0);
    add("好", &["hao"], -5.5);
    add("你好", &["ni", "hao"], -6.0);
    add("里", &["li"], -6.2);
    add("是", &["shi"], -4.5);
    add("四", &["si"], -6.0);
    add("中国", &["zhong", "guo"], -4.0);
    add("中国人民", &["zhong", "guo", "ren", "min"], -7.0);
    add("走", &["zou"], -6.0);
    add("周", &["zhou"], -6.5);
    add("金", &["jin"], -5.8);
    add("京", &["jing"], -6.1);
    add("绿", &["lv"], -6.5);
    add("女", &["nv"], -6.3);
    add("西安", &["xi", "an"], -8.0);
    add("先", &["xian"], -6.5);
    Lexicon::build(syllables, entries)
}

#[test]
fn initials_find_words_by_first_letters() {
    let lex = rich_lexicon();
    let cands = lex.decode("nh", &|_| 0.0, 9);
    let texts: Vec<&str> = cands.iter().map(|c| c.text.as_str()).collect();
    assert_eq!(texts[0], "你好", "简拼 nh 应命中 你好：{texts:?}");
    assert!(cands[0].answers_key);

    // 简拼前缀：zg → 中国 / 中国人民
    let zg = lex.decode("zg", &|_| 0.0, 9);
    let zt: Vec<&str> = zg.iter().map(|c| c.text.as_str()).collect();
    assert!(zt.contains(&"中国"), "简拼 zg 候选：{zt:?}");
    assert!(zt.contains(&"中国人民"), "简拼 zg 应前缀命中 中国人民：{zt:?}");

    // 只敲前三个首字母 zgr → 中国人民
    let zgr = lex.decode("zgr", &|_| 0.0, 9);
    assert_eq!(zgr[0].text, "中国人民");
    assert!(!zgr[0].answers_key, "前缀简拼不算覆盖整键");

    // 全拼仍应优先：xian 仍是 先/西安，不被简拼顶掉
    let xian = lex.decode("xian", &|_| 0.0, 9);
    assert_eq!(xian[0].text, "先");
}

#[test]
fn fuzzy_pinyin_matches_misspelled_keys() {
    let lex = rich_lexicon();
    // 平翘舌：zongguo → 中国
    let c1 = lex.decode("zongguo", &|_| 0.0, 9);
    assert_eq!(c1[0].text, "中国", "模糊音 zongguo 候选：{:?}", c1.iter().map(|c| &c.text).collect::<Vec<_>>());
    // 精确拼音仍排在模糊音前：zhou 首选 周，zou 首选 走
    assert_eq!(lex.decode("zhou", &|_| 0.0, 9)[0].text, "周");
    assert_eq!(lex.decode("zou", &|_| 0.0, 9)[0].text, "走");
    // 前后鼻音：jin → 金 精确在前，京 模糊补位
    let c2 = lex.decode("jin", &|_| 0.0, 9);
    assert_eq!(c2[0].text, "金");
    assert!(c2.iter().any(|c| c.text == "京"), "jin 应模糊命中 京");
    // 首字母 n/l 不分：li → 里 精确在前，你 模糊补位
    let c3 = lex.decode("li", &|_| 0.0, 9);
    assert_eq!(c3[0].text, "里");
    assert!(c3.iter().any(|c| c.text == "你"), "li 应模糊命中 你");
    // lv/nv 同理
    let c4 = lex.decode("lv", &|_| 0.0, 9);
    assert!(c4.iter().any(|c| c.text == "女"), "lv 应模糊命中 女");
}

#[test]
fn number_and_date_conversion() {
    use ime_core::convert_number_key;
    assert_eq!(
        convert_number_key("2026n12y25r"),
        Some(vec!["2026年12月25日".to_string(), "2026-12-25".to_string()])
    );
    assert_eq!(convert_number_key("3h20m"), Some(vec!["3时20分".to_string()]));
    assert_eq!(convert_number_key("5w"), Some(vec!["5万".to_string()]));
    assert_eq!(convert_number_key("2026"), None);
    assert_eq!(convert_number_key("abc"), None);
    assert_eq!(convert_number_key(""), None);
}

#[test]
fn pin_block_and_persistence_through_engine() {
    use ime_core::Engine;
    let dir = std::env::temp_dir().join(format!("ime-core-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let lex = rich_lexicon();
    // 把 rich_lexicon 的词典写到数据目录（重新用 RawEntry 组装一份）
    let syllables = lex.syllables.clone();
    let entries: Vec<RawEntry> = lex
        .entries
        .iter()
        .map(|e| RawEntry {
            word: e.word.clone(),
            pinyin: e.pinyin.iter().map(|&s| syllables[s as usize].clone()).collect(),
            log_freq: e.log_freq,
        })
        .collect();
    ime_core::format::write_lexicon(&dir.join("lexicon.bin"), &syllables, &entries).unwrap();
    let user_path = dir.join("user_model.json");
    let _ = std::fs::remove_file(&user_path);

    {
        let mut eng = Engine::load(&dir, Some(user_path.clone()), false).unwrap();
        assert_eq!(eng.candidates("xian", "", 9)[0].text, "先");
        // 固定「西安」到首位
        eng.pin("xian", "西安").unwrap();
        assert_eq!(eng.candidates("xian", "", 9)[0].text, "西安");
        // 删除「先」
        eng.block("先").unwrap();
        let texts: Vec<String> = eng.candidates("xian", "", 9).into_iter().map(|c| c.text).collect();
        assert!(!texts.contains(&"先".to_string()), "删除后不应再出现：{texts:?}");
        // 学一个从未出现在词典里的固定词也能上屏
        eng.pin("nh", "你好呀").unwrap();
        assert_eq!(eng.candidates("nh", "", 9)[0].text, "你好呀");
    }
    // 重新打开：固定 / 删除 / 都还在
    {
        let mut eng = Engine::load(&dir, Some(user_path.clone()), false).unwrap();
        let c = eng.candidates("xian", "", 9);
        assert_eq!(c[0].text, "西安");
        assert!(!c.iter().any(|x| x.text == "先"));
        assert_eq!(eng.candidates("nh", "", 9)[0].text, "你好呀");
        // 数字日期键走转换
        let d = eng.candidates("2026n12y25r", "", 9);
        assert_eq!(d[0].text, "2026年12月25日");
        assert_eq!(d[1].text, "2026-12-25");
        // 清空学习数据
        eng.reset_user().unwrap();
        assert_eq!(eng.candidates("xian", "", 9)[0].text, "先");
        assert!(!user_path.exists());
    }
    let _ = std::fs::remove_dir_all(&dir);
}