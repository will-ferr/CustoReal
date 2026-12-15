import { invoke } from "@tauri-apps/api/core";

import type { AppError, Role, User } from "../types";

/** Wraps a rejected Tauri command's payload — already the serialized
 * `AppError` shape from the backend — so call sites can catch one typed
 * error instead of an untyped rejection reason. */
export class CommandError extends Error {
  constructor(public readonly appError: AppError) {
    super(appError.message ?? appError.code);
    this.name = "CommandError";
  }
}

async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(cmd, args);
  } catch (err) {
    throw new CommandError(err as AppError);
  }
}

/** Thin, typed wrappers around every `#[tauri::command]` the backend
 * exposes — one place that knows the command names and argument shapes, so
 * the rest of the frontend never calls `invoke` directly. */
export const api = {
  login: (username: string, password: string) => call<User>("login", { username, password }),
  logout: () => call<void>("logout"),
  currentUser: () => call<User | null>("current_user"),
  needsBootstrap: () => call<boolean>("needs_bootstrap"),
  bootstrapOwner: (username: string, password: string) =>
    call<User>("bootstrap_owner", { username, password }),
  createUser: (username: string, password: string, role: Role) =>
    call<void>("create_user", { username, password, role }),
};
