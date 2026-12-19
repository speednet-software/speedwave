import {
  CDP_SESSION_NOT_FOUND,
  cdpErrorCode,
  CdpTimeout,
  sendCommand,
  SNAPSHOT_PARAMS,
  type CdpTarget,
} from "./debugger.ts";
import { ElementBook } from "./elements.ts";
import { adFrameIds, type FrameSessions } from "./frame-sessions.ts";
import { pageOf } from "./paging.ts";
import { documentUrls } from "./snapshot.ts";
import { failure, MAX_SKIPPED_FRAMES, type ErrorCode, type OpResult } from "./protocol.ts";
import { extractPage, type FrameCapture, type PageExtract } from "./text.ts";
import type { ElementRef, SessionTab } from "../shared/types.ts";

export async function childCaptures(
  tabId: number,
  frames: FrameSessions,
  timeoutMs: number | undefined,
): Promise<{ capture: FrameCapture; target: CdpTarget | null }[]> {
  const read = await Promise.all(
    frames.list(tabId).map(async (child) => {
      const target: CdpTarget = { tabId, sessionId: child.sessionId };
      try {
        const snapshot = await sendCommand(target, "DOMSnapshot.captureSnapshot", SNAPSHOT_PARAMS, timeoutMs);
        return { capture: { snapshot, url: child.url, frame: child.targetId }, target };
      } catch (error) {
        if (cdpErrorCode(error) === CDP_SESSION_NOT_FOUND) {
          frames.drop(tabId, child.sessionId);
          return null;
        }
        return { capture: { snapshot: null, url: child.url, frame: child.targetId }, target: null };
      }
    }),
  );
  return read.filter((entry) => entry !== null);
}

async function adFrames(targets: CdpTarget[], timeoutMs: number | undefined): Promise<Set<string>> {
  const trees = await Promise.all(
    targets.map((target) => sendCommand(target, "Page.getFrameTree", {}, timeoutMs).catch(() => null)),
  );
  return new Set(trees.flatMap(adFrameIds));
}

interface PageRead {
  read: OpResult;
  page: ReadMarks | null;
}

export interface ReadMarks {
  links: number[];
  elements: ElementRef[];
  nextElement: number;
  passwords: string[];
}

export async function readPage(
  tab: SessionTab,
  cursor: number | null,
  frames: FrameSessions,
  allowsFrame: (origin: string) => boolean,
  isProtected: (url: string) => boolean,
  timeoutMs: number | undefined,
  act: boolean,
): Promise<PageRead> {
  const tabTarget: CdpTarget = { tabId: tab.tabId };
  let snapshot: unknown;
  try {
    await frames.arm(tab.tabId, timeoutMs);
    snapshot = await sendCommand(tabTarget, "DOMSnapshot.captureSnapshot", SNAPSHOT_PARAMS, timeoutMs);
  } catch (error) {
    return unread(error instanceof CdpTimeout ? "TIMEOUT" : "TAB_UNAVAILABLE");
  }
  const children = await childCaptures(tab.tabId, frames, timeoutMs);
  const captured = [snapshot, ...children.flatMap((c) => (c.capture.snapshot === null ? [] : [c.capture.snapshot]))].map(documentUrls);
  if (captured.some((urls) => urls === null)) {
    return unread("INTERNAL");
  }
  const urls = [...captured.flatMap((u) => u ?? []), ...children.flatMap((c) => (c.capture.url === null ? [] : [c.capture.url]))];
  if (urls.some(isProtected)) {
    return unread("USER_STEP");
  }
  const targets = [tabTarget, ...children.flatMap((c) => (c.target === null ? [] : [c.target]))];
  const ads = await adFrames(targets, timeoutMs);
  const book = act ? new ElementBook(tab.elements, tab.nextElement) : null;
  let page: PageExtract;
  try {
    page = extractPage([{ snapshot, url: null }, ...children.map((c) => c.capture)], ads, allowsFrame, book);
  } catch {
    return unread("INTERNAL");
  }
  if (page.origin === null) {
    return unread("TAB_UNAVAILABLE");
  }
  const part = pageOf(page.text, cursor);
  const result = {
    tab: tab.ref,
    origin: page.origin,
    text: part.text,
    cursor: part.cursor,
    skipped_frames: page.skippedFrames.slice(0, MAX_SKIPPED_FRAMES),
    ...(act && page.frameOrigins.length > 0 ? { frame_origins: page.frameOrigins } : {}),
  };
  const marks: ReadMarks = {
    links: page.links,
    elements: book?.entries ?? [],
    nextElement: book?.next ?? tab.nextElement,
    passwords: page.passwords,
  };
  return { read: { result, error: null }, page: marks };
}

function unread(code: ErrorCode): PageRead {
  return { read: failure(code), page: null };
}
