import type { Platform, ProjectPlatform, SessionEvent } from "../platform";

/**
 * One opening of a project in the UI, from the moment the core describes it until another project
 * (or the same one again) takes its place. Work started for it compares it with the current one
 * after each wait, and its calls carry its id, so the core refuses the ones that come too late.
 * Ending it stops everything that listens through it, at once.
 */
export class ProjectSession {
  readonly id: number;
  /** The core's commands for this project. They fail with `sessionEnded` once another one is open. */
  readonly core: ProjectPlatform;
  #ended = false;
  /** Stops each listener. */
  readonly #listening = new Set<() => void>();

  constructor(platform: Platform, id: number) {
    this.id = id;
    this.core = platform.project(id);
  }

  get ended() {
    return this.#ended;
  }

  /** Call `handler` with the events of this session's background work, until it ends or the returned function is called. */
  listen(handler: (event: SessionEvent) => void): () => void {
    if (this.#ended) return () => {};
    const unsubscribe = this.core.onEvent((event) => {
      if (!this.#ended) handler(event);
    });
    const stop = () => {
      if (this.#listening.delete(stop)) unsubscribe();
    };
    this.#listening.add(stop);
    return stop;
  }

  end() {
    this.#ended = true;
    for (const stop of [...this.#listening]) stop();
  }
}
