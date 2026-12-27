// Keep the desktop splash as the first visible surface in development too.
#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() {
  app_lib::run();
}
