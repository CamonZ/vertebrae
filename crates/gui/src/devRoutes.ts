/**
 * Review-surface routes (router.tsx). The thinking-lines gallery and
 * the dictation preview it links to are registered in every build, the gallery's
 * sidebar icon hidden until ⌃⌥⌘⇧G; the flow player is registered in dev
 * builds only (`import.meta.env.DEV`).
 */
export const THINKING_LINES_GALLERY_PATH = "/galleries/thinking-lines";
export const DEV_FLOWS_PATH = "/dev/flows";
export const DICTATION_PREVIEW_PATH = "/dev/dictation";
