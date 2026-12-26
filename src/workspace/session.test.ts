import { afterEach, describe, expect, it, vi } from "vitest";
import type { ProjectEvent } from "../platform/bindings";
import type { SessionEvent } from "../platform";
import { createTauriPlatform } from "../platform/tauri";
import { fakePlatform } from "../test/fakePlatform";
import { ProjectSession } from "./session";

const progress = (checked: number): ProjectEvent => ({ kind: "toolchain.progress", data: { checked, total: 7 } });
const platform = createTauriPlatform(async () => ({ kind: "ack" }), "off");
const send = (session: number, event: ProjectEvent) =>
  window.dispatchEvent(new CustomEvent("pendulum:session-event", { detail: { session, task: 1, event } }));

afterEach(() => vi.restoreAllMocks());

describe("a project session", () => {
  it("hears its own events, and none once it has ended", () => {
    const [first, second] = [new ProjectSession(platform, 1), new ProjectSession(platform, 2)];
    const heard: [string, SessionEvent["session"]][] = [];
    first.listen(({ session }) => heard.push(["first", session]));
    second.listen(({ session }) => heard.push(["second", session]));
    send(1, progress(1));
    first.end();
    send(1, progress(2));
    send(2, progress(1));
    second.end();
    send(2, progress(2));
    expect(heard).toEqual([
      ["first", 1],
      ["second", 2],
    ]);
  });

  it("stops at once when it ends while an event is being delivered", () => {
    const session = new ProjectSession(platform, 1);
    const later = vi.fn();
    session.listen(() => session.end());
    session.listen(later);
    send(1, progress(1));
    expect(session.ended).toBe(true);
    expect(later).not.toHaveBeenCalled();
  });

  it("drops an event that a platform still delivers after it ended", () => {
    let deliver: (event: SessionEvent) => void = () => {};
    const session = new ProjectSession(fakePlatform({ onEvent: (handler) => ((deliver = handler), () => {}) }), 1);
    const handler = vi.fn();
    session.listen(handler);
    session.end();
    deliver({ session: 1, task: 1, event: progress(1) });
    expect(handler).not.toHaveBeenCalled();
  });

  it("unsubscribes each listener exactly once, however it stops", () => {
    const unsubscribe = vi.fn();
    const onEvent = vi.fn(() => unsubscribe);
    const session = new ProjectSession(fakePlatform({ onEvent }), 1);
    const stop = session.listen(() => {});
    session.listen(() => {});
    stop();
    stop();
    expect(unsubscribe).toHaveBeenCalledTimes(1);
    session.end();
    session.end();
    stop();
    expect(unsubscribe).toHaveBeenCalledTimes(2);
    session.listen(() => {})();
    expect(onEvent).toHaveBeenCalledTimes(2); // an ended session starts no more
  });
});
