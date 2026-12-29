//! 进程级控制台 UTF-8 守卫（对应 C++ 版 `tool_console` 的 `Session`）。
//!
//! Windows 控制台默认按系统 ANSI 代码页解释字节，中文输出会变成乱码；这里在
//! 进程生命周期内把输入输出代码页切到 UTF-8，析构时恢复原值。非 Windows 平台
//! 什么都不做（终端本来就是 UTF-8）。
//!
//! 命令行实参不需要额外处理：Rust 的 `std::env::args_os` 在 Windows 上就是按
//! UTF-16 命令行取的，不会经过 ANSI 代码页。

/// 进程级控制台守卫。
///
/// 在 `main` 开头构造、进程结束时析构（`Drop` 恢复原代码页）。
pub struct Session {
    /// 原来的输出代码页（0 表示没有控制台，不恢复）
    #[cfg(windows)]
    output_code_page: u32,
    /// 原来的输入代码页（0 表示没有控制台，不恢复）
    #[cfg(windows)]
    input_code_page: u32,
}

#[cfg(windows)]
impl Default for Session {
    /// 与 [`Session::new`] 相同（`clippy` 要求成对实现）。
    fn default() -> Self {
        Session::new()
    }
}

#[cfg(not(windows))]
impl Default for Session {
    /// 与 [`Session::new`] 相同（`clippy` 要求成对实现）。
    fn default() -> Self {
        Session::new()
    }
}

#[cfg(windows)]
impl Session {
    /// 切到 UTF-8 控制台，并把 `PYTHONIOENCODING` 设成 `utf-8`。
    pub fn new() -> Self {
        use windows_sys::Win32::System::Console::{
            GetConsoleCP, GetConsoleOutputCP, SetConsoleCP, SetConsoleOutputCP,
        };
        // 不依赖 `GetConsoleWindow`：ConPTY / 重定向时仍可能有有效的控制台代码页
        let output_code_page = unsafe { GetConsoleOutputCP() };
        let input_code_page = unsafe { GetConsoleCP() };
        if output_code_page != 0 {
            unsafe { SetConsoleOutputCP(CP_UTF8) };
        }
        if input_code_page != 0 {
            unsafe { SetConsoleCP(CP_UTF8) };
        }
        // 开发子进程（发布脚本这类 Python 工具）的输出也按 UTF-8
        std::env::set_var("PYTHONIOENCODING", "utf-8");
        Session {
            output_code_page,
            input_code_page,
        }
    }
}

#[cfg(windows)]
impl Drop for Session {
    /// 先冲掉标准流，再恢复原来的代码页。
    fn drop(&mut self) {
        let _ = std::io::Write::flush(&mut std::io::stdout());
        let _ = std::io::Write::flush(&mut std::io::stderr());
        use windows_sys::Win32::System::Console::{SetConsoleCP, SetConsoleOutputCP};
        if self.output_code_page != 0 {
            unsafe { SetConsoleOutputCP(self.output_code_page) };
        }
        if self.input_code_page != 0 {
            unsafe { SetConsoleCP(self.input_code_page) };
        }
    }
}

#[cfg(windows)]
/// UTF-8 的代码页号（`CP_UTF8`）。
const CP_UTF8: u32 = 65001;

#[cfg(not(windows))]
impl Session {
    /// 非 Windows 平台：终端天然是 UTF-8，什么都不用做。
    pub fn new() -> Self {
        Session {}
    }
}
