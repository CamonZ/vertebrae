/**
 * Review-surface routes (router.tsx). The thinking-lines gallery is
 * registered in every build, its sidebar icon hidden until ⌃⌥⌘⇧G; the flow
 * player and the dictation preview are registered in dev builds only (`import.meta.env.DEV`).
 */
export const THINKING_LINES_GALLERY_PATH = "/galleries/thinking-lines";
export const DEV_FLOWS_PATH = "/dev/flows";
export const DEV_DICTATION_PATH = "/dev/dictation";
