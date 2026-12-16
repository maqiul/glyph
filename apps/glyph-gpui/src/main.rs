// release 版按 GUI 子系统编译，去掉启动时闪过的控制台窗口；debug 保留控制台便于看日志。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    glyph_ui::shell::run();
}
