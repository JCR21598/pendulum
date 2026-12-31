// What pdf.js needs besides its code, bundled with the app so that every PDF renders offline and looks the
// same on each computer: the 14 standard fonts, which PDFs may leave out, the character maps of Chinese,
// Japanese and Korean fonts, and the decoders for JPEG 2000 and JBIG2 images. `vite.config.ts` puts them
// under ASSET_FOLDER.

/** Relative to the page. */
export const ASSET_FOLDER = "pdfjs/";

type AssetKind = "standardFontDataUrl" | "cMapUrl" | "wasmUrl";

/**
 * Fetches them for pdf.js. Its own way depends on the page's protocol, which is `tauri:` or `http:` by
 * platform, and on functions that WebKit has only since macOS 15.
 */
export class AssetFetcher {
  readonly #folders: Record<AssetKind, string>;

  constructor(folders: Record<AssetKind, string>) {
    this.#folders = folders;
  }

  async fetch({ kind, filename }: { kind: AssetKind; filename: string }): Promise<Uint8Array> {
    const response = await fetch(this.#folders[kind] + filename);
    if (!response.ok) throw new Error(`${filename} is missing from the app`);
    return new Uint8Array(await response.arrayBuffer());
  }
}

/** The options for `getDocument`, for a page at `base`. */
export function assetOptions(base: string) {
  const folder = (name: string) => new URL(`${ASSET_FOLDER}${name}/`, base).href;
  return {
    standardFontDataUrl: folder("standard_fonts"),
    cMapUrl: folder("cmaps"),
    cMapPacked: true,
    wasmUrl: folder("wasm"),
    BinaryDataFactory: AssetFetcher,
    useWorkerFetch: false,
    // Rather than whatever this computer has by the same names.
    useSystemFonts: false,
  };
}
