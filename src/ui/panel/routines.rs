use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
};

type Catalog = BTreeMap<String, String>;
type Result<T> = std::result::Result<T, &'static str>;
const USAGE: &str = "/routine save 名前 目的 | 手順 または list / remove 名前 / run 名前";
const INVALID: &str = "名前は英数字・日本語・_-で32文字以内、手順は各200文字以内で10件までです";
const STORAGE: &str = "ルーチンの保存先を確認してください";
const MISSING: &str = "一致するルーチンがありません";

pub(super) enum Outcome {
    Local(String),
    Prompt(String),
}

enum Command<'a> {
    List,
    Save(&'a str, &'a str),
    Remove(&'a str),
    Run(&'a str),
}

fn typed_command(input: &str) -> Result<Command<'_>> {
    let (verb, args) = input.split_once(' ').unwrap_or((input, ""));
    match (verb, args.trim()) {
        ("list", "") => Ok(Command::List),
        ("save", args) => {
            let (name, goal) = args.split_once(' ').ok_or(USAGE)?;
            Ok(Command::Save(name, goal.trim()))
        }
        ("remove", name) => Ok(Command::Remove(name)),
        ("run", name) => Ok(Command::Run(name)),
        _ => Err(USAGE),
    }
}

fn voice_command(input: &str) -> Option<Command<'_>> {
    let input = input.strip_suffix('。').unwrap_or(input);
    let name = input.strip_prefix("ルーチン")?.strip_suffix("を実行")?;
    Some(Command::Run(name.trim()))
}

pub(super) fn resolve(input: &str, typed: bool) -> Option<Result<Outcome>> {
    let command = if typed {
        let args = input.trim().strip_prefix("/routine")?;
        typed_command(args.strip_prefix(' ').unwrap_or(""))
    } else {
        Ok(voice_command(input)?)
    };
    Some(command.and_then(|cmd| {
        let root = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .ok_or(STORAGE)?;
        execute(&root.join("PiFreefall"), cmd)
    }))
}

fn valid_name(name: &str) -> bool {
    (1..=32).contains(&name.chars().count())
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-'))
}

fn validate(catalog: &Catalog) -> Result<()> {
    if catalog.len() > 32 {
        return Err("ルーチンは32件までです");
    }
    for (name, goal) in catalog {
        if !valid_name(name)
            || goal.split('|').count() > 10
            || goal.chars().any(char::is_control)
            || goal.split('|').any(|s| {
                s.trim().is_empty() || s.trim_start().starts_with('/') || s.chars().count() > 200
            })
        {
            return Err(INVALID);
        }
    }
    Ok(())
}

fn load(path: &Path) -> Result<Catalog> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Catalog::new()),
        Err(_) => return Err(STORAGE),
    };
    let mut bytes = Vec::new();
    file.take(300_001)
        .read_to_end(&mut bytes)
        .map_err(|_| STORAGE)?;
    if bytes.len() > 300_000 {
        return Err(STORAGE);
    }
    let catalog = serde_json::from_slice(&bytes).map_err(|_| STORAGE)?;
    validate(&catalog)?;
    Ok(catalog)
}

fn execute(dir: &Path, cmd: Command<'_>) -> Result<Outcome> {
    fs::create_dir_all(dir).map_err(|_| STORAGE)?;
    let lock = File::options()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(dir.join("routines.lock"))
        .map_err(|_| STORAGE)?;
    lock.try_lock().map_err(|_| "ルーチンは使用中です")?;
    let path = dir.join("routines.json");
    let mut catalog = load(&path)?;
    let reply = match cmd {
        Command::List => {
            let names = catalog.keys().cloned().collect::<Vec<_>>();
            return Ok(Outcome::Local(if names.is_empty() {
                "保存済みルーチンはありません".into()
            } else {
                names.join("、")
            }));
        }
        Command::Run(name) => {
            let goal = catalog.get(name).ok_or(MISSING)?;
            return Ok(Outcome::Prompt(format!(
                "現在のモードと承認条件を守り、まず現在の画面を読み直してください。過去の参照や操作を再利用せず、観察結果から次の目的・手順を再計画してください。確認できなければ停止してください。\n{goal}"
            )));
        }
        Command::Save(name, goal) => {
            if catalog.insert(name.into(), goal.into()).is_some() {
                return Err("同名のルーチンがあります");
            }
            validate(&catalog)?;
            format!("「{name}」を保存しました")
        }
        Command::Remove(name) => {
            catalog.remove(name).ok_or(MISSING)?;
            format!("「{name}」を削除しました")
        }
    };
    let temp = path.with_extension("tmp");
    fs::write(&temp, serde_json::to_vec(&catalog).map_err(|_| STORAGE)?)
        .and_then(|_| fs::rename(temp, path))
        .map_err(|_| STORAGE)?;
    Ok(Outcome::Local(reply))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_goals_are_local_and_only_exact_names_produce_prompts() {
        let dir = std::env::temp_dir().join(format!("pi-routines-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let run = |s: &str| execute(&dir, typed_command(s)?);
        assert!(matches!(
            run("save 朝 予定を見る | 要約する"),
            Ok(Outcome::Local(_))
        ));
        assert!(run("save 朝 上書き").is_err());
        assert!(matches!(run("list"), Ok(Outcome::Local(s)) if s == "朝"));
        assert!(run("run 朝食").is_err());
        assert!(voice_command("朝").is_none());
        assert!(voice_command("ルーチン朝を実行しない").is_none());
        let voice = execute(&dir, voice_command("ルーチン朝を実行。").unwrap());
        for result in [voice, run("run 朝")] {
            assert!(
                matches!(result, Ok(Outcome::Prompt(p)) if p.contains("画面を読み直し") && p.ends_with("予定を見る | 要約する") && !p.starts_with('/'))
            );
        }
        assert!(run("remove 朝").is_ok());
        assert!(run("run 朝").is_err());
        for invalid in [
            "save 朝 /quit",
            "save 朝 a | /quit",
            "save 朝 a||b",
            "save 朝 a\nb",
            "save ../x a",
        ] {
            assert!(run(invalid).is_err());
        }
        assert!(run(&format!("save 朝 {}", "あ".repeat(201))).is_err());
        let path = dir.join("routines.json");
        fs::write(&path, r#"{"朝":"/quit"}"#).unwrap();
        assert!(run("run 朝").is_err());
        assert!(run("save 夜 予定").is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), r#"{"朝":"/quit"}"#);
        fs::remove_dir_all(dir).unwrap();
    }
}
