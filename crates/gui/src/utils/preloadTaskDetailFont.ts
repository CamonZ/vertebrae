const DETAIL_FONTS = [
  "italic 400 20px Newsreader",
  "400 13px Geist",
  '400 11px "JetBrains Mono"',
];

export function preloadTaskDetailFont(
  fonts: Pick<FontFaceSet, "load"> | undefined = (document as { fonts?: FontFaceSet }).fonts
): Promise<void> {
  if (typeof fonts?.load !== "function") return Promise.resolve();
  return Promise.all(
    DETAIL_FONTS.map((font) => Promise.resolve().then(() => fonts.load(font, "Realtime task 0123456789")))
  ).then(
    () => undefined,
    () => undefined
  );
}

export async function preloadTaskDetailFontAfterStyles(): Promise<void> {
  if (document.readyState !== "complete") {
    await new Promise<void>((resolve) => {
      window.addEventListener(
        "load",
        () => {
          resolve();
        },
        { once: true }
      );
    });
  }
  await preloadTaskDetailFont();
  const fonts = (document as { fonts?: FontFaceSet }).fonts;
  if (fonts) await fonts.ready.catch(() => undefined);
}
