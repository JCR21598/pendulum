import type { Platform, ProjectPlatform } from "../platform";

/**
 * One opening of a project in the UI, from the moment the core describes it until another project
 * (or the same one again) takes its place. Work started for it compares it with the current one
 * after each wait, and its calls carry its id, so the core refuses the ones that come too late.
 */
export class ProjectSession {
  readonly id: number;
  /** The core's commands for this project. They fail with `sessionEnded` once another one is open. */
  readonly core: ProjectPlatform;
  #ended = false;

  constructor(platform: Platform, id: number) {
    this.id = id;
    this.core = platform.project(id);
  }

  get ended() {
    return this.#ended;
  }

  end() {
    this.#ended = true;
  }
}
