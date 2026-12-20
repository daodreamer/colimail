import { invoke } from "@tauri-apps/api/core";

/** Returns the version of the running application, as reported by Rust. */
export function queryAppVersion(): Promise<string> {
  return invoke("query_app_version");
}
