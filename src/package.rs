//! `zip` 子命令：把打包工作委托给 Python 标准库发布脚本（对应 C++
//! `package.cpp`）。
//!
//! 这里不做任何 ZIP 压缩：脚本以模板形式内嵌进可执行文件，运行时写到临时
//! 目录里再交给 Python 3.11+（可用 `HAREPARSE_PYTHON` 指定解释器）。参数直接
//! 传递、不经过 shell，所以带空格或中文的路径也是安全的。

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::i18n::{self, Language};
use crate::utils::load_template;

/// 内嵌发布脚本的模板名（`templates/package_compiler.py.tmpl`）。
const SCRIPT_NAME: &str = "package_compiler.py";
/// 写进临时目录的脚本文件名。
const SCRIPT_FILE: &str = "package_compiler.py";
/// 定位解释器用的环境变量。
const PYTHON_ENV: &str = "HAREPARSE_PYTHON";

/// 本次独占目录内的脚本；离开作用域时删掉脚本与目录（不递归处理外来文件）。
struct ScriptCleanup {
    /// 脚本路径
    file: PathBuf,
    /// 独占目录
    directory: PathBuf,
}

impl Drop for ScriptCleanup {
    /// 离开作用域时清理临时映像文件与目录（忽略清理失败）。
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.file);
        let _ = fs::remove_dir(&self.directory);
    }
}

/// 获取当前映像路径，避免按 PATH 启动时打包错误文件。
///
/// 取不到当前映像时退回 `program` 的绝对路径；两者都失败返回空串。
fn executable_path(program: &str) -> String {
    if let Ok(current) = env::current_exe() {
        return current.to_string_lossy().into_owned();
    }
    match fs::canonicalize(program) {
        Ok(path) => path.to_string_lossy().into_owned(),
        Err(_) => String::new(),
    }
}

/// 取解释器命令名：`HAREPARSE_PYTHON` 优先，否则按平台取默认值。
fn python_command() -> String {
    if let Ok(configured) = env::var(PYTHON_ENV) {
        if !configured.is_empty() {
            return configured;
        }
    }
    if cfg!(windows) {
        "python".to_string()
    } else {
        "python3".to_string()
    }
}

/// 在一个干净的子目录里建临时目录；成功返回目录路径。
fn create_work_directory() -> Option<PathBuf> {
    let root = env::temp_dir();
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_nanos())
        .unwrap_or(0);
    for index in 0..100u32 {
        let directory = root.join(format!("hareparse-package-{stamp}-{index}"));
        if fs::create_dir(&directory).is_ok() {
            return Some(directory);
        }
    }
    None
}

/// 运行 Python 打包脚本，参数直接传递而不经过 shell。
///
/// * `program`：当前程序路径（用于在取不到自身映像时兜底）。
/// * `output`：可选 ZIP 路径，空串表示用脚本的默认输出名。
///
/// 返回子进程退出码；定位可执行文件、建目录、写脚本或启动解释器失败时
/// 打印说明并返回 1。
pub fn package_executable(program: &str, output: &str) -> i32 {
    let compiler = executable_path(program);
    if compiler.is_empty() {
        eprintln!("{}", i18n::text("无法定位 HareParse 可执行文件"));
        return 1;
    }
    let Some(directory) = create_work_directory() else {
        eprintln!("{}", i18n::text("无法创建打包脚本临时目录"));
        return 1;
    };
    let script = directory.join(SCRIPT_FILE);
    let _cleanup = ScriptCleanup { file: script.clone(), directory: directory.clone() };
    if let Err(error) = fs::write(&script, load_template(SCRIPT_NAME).as_str()) {
        eprintln!("{}：{error}", i18n::text("无法写入打包脚本"));
        return 1;
    }

    let python = python_command();
    let language = match i18n::language() {
        Language::Zh => "zh",
        _ => "en",
    };
    let mut command = Command::new(&python);
    command
        .arg(&script)
        .arg("HareParse")
        .arg("--compiler")
        .arg(&compiler)
        .arg("--ui-lang")
        .arg(language);
    if !output.is_empty() {
        command.arg("--out").arg(output);
    }
    match command.status() {
        Ok(status) => status.code().unwrap_or(1),
        Err(_) => {
            eprintln!(
                "{}",
                i18n::text("打包需要 Python 3.11+；可设置 HAREPARSE_PYTHON")
            );
            1
        }
    }
}
