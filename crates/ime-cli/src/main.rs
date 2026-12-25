//! M0 命令行验证壳。
//!
//! 子命令：
//!   ime-cli --interactive        交互打字（默认）：输入拼音回车看候选，输入编号上屏
//!   ime-cli --key nihao          单键查看候选
//!   ime-cli --test               整句测试集：关/开重排的 Top-1 命中对比 + 逐键延迟
//!   ime-cli --bench              延迟基准（逐键，含 p50/p95/最大值）
//!
//! 公共参数：--data <dir> 词典/模型目录；--user <file> 本地词频文件；--no-rerank 关闭重排；--limit <n>。

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use ime_core::{context_tail, Candidate, Engine};

struct Args {
    data: PathBuf,
    user: Option<PathBuf>,
    rerank: bool,
    limit: usize,
    mode: Mode,
}

enum Mode {
    Interactive,
    Key(String),
    Test,
    Bench,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        data: PathBuf::from("data"),
        user: Some(PathBuf::from("userdata/user_model.json")),
        rerank: true,
        limit: 9,
        mode: Mode::Interactive,
    };
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < argv.len() {
        match argv[i].as_str() {
            "--interactive" => args.mode = Mode::Interactive,
            "--test" => args.mode = Mode::Test,
            "--bench" => args.mode = Mode::Bench,
            "--key" => {
                i += 1;
                args.mode = Mode::Key(argv.get(i).ok_or("--key 缺少拼音参数")?.clone());
            }
            "--data" => {
                i += 1;
                args.data = PathBuf::from(argv.get(i).ok_or("--data 缺少目录")?);
            }
            "--user" => {
                i += 1;
                args.user = Some(PathBuf::from(argv.get(i).ok_or("--user 缺少文件路径")?));
            }
            "--no-user" => args.user = None,
            "--no-rerank" => args.rerank = false,
            "--limit" => {
                i += 1;
                args.limit = argv
                    .get(i)
                    .ok_or("--limit 缺少数字")?
                    .parse()
                    .map_err(|_| "--limit 需要正整数")?;
            }
            "-h" | "--help" => {
                println!("用法：ime-cli [--interactive | --key <拼音> | --test | --bench] [--data <目录>] [--user <文件> | --no-user] [--no-rerank] [--limit <n>]");
                std::process::exit(0);
            }
            other => return Err(format!("未知参数：{other}")),
        }
        i += 1;
    }
    if args.limit == 0 {
        return Err("--limit 需要正整数".into());
    }
    Ok(args)
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("参数错误：{e}");
            return ExitCode::FAILURE;
        }
    };
    let mut engine = match Engine::load(&args.data, args.user.clone(), args.rerank) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("加载引擎失败：{e}");
            eprintln!("提示：先在 local-ime 目录运行 `cargo run -p ime-dict --release -- --raw data/raw --out data` 生成 data/lexicon.bin");
            return ExitCode::FAILURE;
        }
    };

    let result = match &args.mode {
        Mode::Interactive => interactive(&mut engine, &args),
        Mode::Key(k) => show_key(&mut engine, k, &args),
        Mode::Test => run_test(&args),
        Mode::Bench => run_bench(&mut engine, &args),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("运行出错：{e}");
            ExitCode::FAILURE
        }
    }
}

fn fmt_candidates(cands: &[Candidate], promoted: Option<usize>) -> String {
    let mut s = String::new();
    for (i, c) in cands.iter().enumerate() {
        let tag = match promoted {
            Some(p) if i == 0 && p != 0 => "  ← 模型改排",
            _ => "",
        };
        let kind = if !c.answers_key { "（前缀）" } else if c.trusted_dictionary_hit { "（词典整键）" } else { "" };
        s.push_str(&format!("{}. {}  [{:.2}]{}{}\n", i + 1, c.text, c.score, kind, tag));
    }
    s
}

fn show_key(engine: &mut Engine, key: &str, args: &Args) -> Result<(), String> {
    let t0 = Instant::now();
    let cands = engine.candidates(key, "", args.limit);
    let elapsed = t0.elapsed().as_secs_f64() * 1000.0;
    if cands.is_empty() {
        println!("（无候选：{key}）");
        return Ok(());
    }
    print!("{}", fmt_candidates(&cands, engine.last_rerank));
    println!("耗时 {elapsed:.2} ms，重排={}", if engine.reranker_enabled() { "开" } else { "关" });
    Ok(())
}

fn interactive(engine: &mut Engine, args: &Args) -> Result<(), String> {
    println!("本地输入法 M0 命令行壳 | 重排模型：{}", if engine.reranker_enabled() { "已启用 (4M)" } else { "未启用" });
    println!("输入拼音后回车看候选；输入编号上屏；:q 退出；:reset 清空上文；:ctx 查看上文");
    let mut context = String::new();
    let mut last: Vec<Candidate> = Vec::new();
    let stdin = std::io::stdin();
    loop {
        print!("拼音> ");
        std::io::stdout().flush().ok();
        let mut line = String::new();
        let n = stdin.lock().read_line(&mut line).map_err(|e| e.to_string())?;
        if n == 0 {
            println!();
            break;
        }
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if line == ":q" || line == ":quit" || line == ":exit" {
            break;
        }
        if line == ":reset" {
            context.clear();
            last.clear();
            println!("（上文已清空）");
            continue;
        }
        if line == ":ctx" {
            println!("上文：[{context}]");
            continue;
        }
        if line.chars().all(|c| c.is_ascii_digit()) {
            let idx: usize = match line.parse::<usize>() {
                Ok(v) if v >= 1 => v - 1,
                _ => {
                    println!("编号无效");
                    continue;
                }
            };
            if let Some(c) = last.get(idx).cloned() {
                context.push_str(&c.text);
                if context.chars().count() > 200 {
                    let keep: String = context.chars().skip(context.chars().count() - 100).collect();
                    context = keep;
                }
                if let Err(e) = engine.learn(&c) {
                    eprintln!("[警告] 本地词频写入失败：{e}");
                }
                println!("上屏：{}", c.text);
                last.clear();
            } else {
                println!("没有这个编号");
            }
            continue;
        }
        let t0 = Instant::now();
        let cands = engine.candidates(line, &context_tail(&context, 60), args.limit);
        let elapsed = t0.elapsed().as_secs_f64() * 1000.0;
        if cands.is_empty() {
            println!("（无候选）");
            last.clear();
            continue;
        }
        print!("{}", fmt_candidates(&cands, engine.last_rerank));
        println!("-- {elapsed:.2} ms");
        last = cands;
    }
    let _ = engine.user.save();
    println!("已退出，本地词频已保存。");
    Ok(())
}

/// 整句测试集（键 → 期望文本）。
const TEST_CASES: &[(&str, &str)] = &[
    ("woaibeijingtiananmen", "我爱北京天安门"),
    ("jintiantianqizhenhao", "今天天气真好"),
    ("nihaoshijie", "你好世界"),
    ("woshiyigechengxuyuan", "我是一个程序员"),
    ("zhongguorenmin", "中国人民"),
    ("mingtiantianqizhidaoshenme", "明天天气知道什么"),
    ("qingni bangwo dakai wenjian", "请你帮我打开文件"),
    ("woxiangqunaer", "我想去哪儿"),
    ("zheshiwomendejia", "这是我们的家"),
    ("xianzaishijidian", "现在是几点"),
    ("xianzaishijidianle", "现在几点了"),
];

fn run_test(args: &Args) -> Result<(), String> {
    let keys: Vec<&str> = TEST_CASES.iter().map(|(k, _)| *k).collect();
    let expect: Vec<&str> = TEST_CASES.iter().map(|(_, e)| *e).collect();

    for (label, rerank) in [("关闭重排（纯词典 + 本地学习）", false), ("开启重排（+ 4M 字级模型）", true)] {
        let mut engine = Engine::load(&args.data, None, rerank && args.rerank)
            .map_err(|e| e.to_string())?;
        let mut hit = 0usize;
        let mut latencies: Vec<f64> = Vec::new();
        let mut worst_key = String::new();
        let mut worst_ms = 0.0f64;
        println!("\n=== {label} ===");
        for (k, exp) in keys.iter().zip(expect.iter()) {
            let cands = engine.candidates(k, "", 9);
            let got = cands.first().map(|c| c.text.as_str()).unwrap_or("");
            let ok = got == *exp;
            if ok {
                hit += 1;
            }
            println!(
                "{} [{k}] → {} 期望 {} {}",
                if ok { "✔" } else { "✘" },
                got,
                exp,
                if ok { String::new() } else { format!("（第2候选：{}）", cands.get(1).map(|c| c.text.as_str()).unwrap_or("-")) }
            );
            // 逐键:模拟用户一个字母一个字母敲
            for (pos, _) in k.char_indices().skip(1) {
                let prefix = &k[..pos];
                let t0 = Instant::now();
                let _ = engine.candidates(prefix, "", 9);
                let ms = t0.elapsed().as_secs_f64() * 1000.0;
                latencies.push(ms);
                if ms > worst_ms {
                    worst_ms = ms;
                    worst_key = prefix.to_string();
                }
            }
        }
        latencies.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let p = |q: f64| -> f64 {
            if latencies.is_empty() {
                0.0
            } else {
                latencies[((latencies.len() - 1) as f64 * q).round() as usize]
            }
        };
        let over = latencies.iter().filter(|&&v| v > 16.0).count();
        println!("Top-1 命中：{hit}/{}", keys.len());
        println!(
            "逐键延迟（{} 次按键）：p50 {:.2} ms / p95 {:.2} ms / 最大 {:.2} ms（{worst_key}），超过 16 ms 的按键 {over} 次",
            latencies.len(),
            p(0.50),
            p(0.95),
            worst_ms
        );
    }
    Ok(())
}

fn run_bench(engine: &mut Engine, args: &Args) -> Result<(), String> {
    let key = "woaibeijingtiananmen";
    let mut latencies = Vec::new();
    for _ in 0..20 {
        for (pos, _) in key.char_indices().skip(1) {
            let prefix = &key[..pos];
            let t0 = Instant::now();
            let _ = engine.candidates(prefix, "", args.limit);
            latencies.push(t0.elapsed().as_secs_f64() * 1000.0);
        }
    }
    latencies.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let idx = |q: f64| latencies[((latencies.len() - 1) as f64 * q).round() as usize];
    println!(
        "逐键基准（{key}，{} 次）：p50 {:.2} ms / p95 {:.2} ms / p99 {:.2} ms / 最大 {:.2} ms，重排={}",
        latencies.len(),
        idx(0.50),
        idx(0.95),
        idx(0.99),
        latencies.last().copied().unwrap_or(0.0),
        if engine.reranker_enabled() { "开" } else { "关" }
    );
    Ok(())
}