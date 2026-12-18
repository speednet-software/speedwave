import { NATIVE_HOST_NAME } from "./protocol.ts";

export interface NativePort {
  postMessage(message: unknown): void;
  disconnect(): void;
  onMessage: { addListener(listener: (message: unknown) => void): void };
  onDisconnect: { addListener(listener: () => void): void };
}

export type DisconnectCause = "host_missing" | "host_forbidden" | "other";

export function openNativePort(): NativePort {
  return chrome.runtime.connectNative(NATIVE_HOST_NAME);
}

export function disconnectCause(): DisconnectCause {
  const message = chrome.runtime.lastError?.message ?? "";
  if (message.includes("not found")) {
    return "host_missing";
  }
  if (message.includes("forbidden")) {
    return "host_forbidden";
  }
  return "other";
}
