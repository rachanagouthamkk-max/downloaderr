export type FileKind = "video" | "image" | "audio" | "archive" | "document" | "folder";

const VIDEO = ["mov", "mp4", "m4v", "mxf", "avi", "mkv", "braw", "r3d", "mts", "m2ts", "webm", "prores"];
const IMAGE = ["jpg", "jpeg", "png", "heic", "heif", "tif", "tiff", "dng", "cr2", "cr3", "arw", "nef", "raf", "psd", "gif", "webp", "exr"];
const AUDIO = ["wav", "mp3", "aac", "flac", "m4a", "aif", "aiff", "ogg"];
const ARCHIVE = ["zip", "rar", "7z", "tar", "gz", "bz2"];

export function extension(name: string): string {
  const i = name.lastIndexOf(".");
  return i > 0 ? name.slice(i + 1).toLowerCase() : "";
}

export function fileKind(name: string, mime: string | null, isFolder = false): FileKind {
  if (isFolder) return "folder";
  const ext = extension(name);
  const m = mime ?? "";
  if (m.startsWith("video/") || VIDEO.includes(ext)) return "video";
  if (m.startsWith("image/") || IMAGE.includes(ext)) return "image";
  if (m.startsWith("audio/") || AUDIO.includes(ext)) return "audio";
  if (ARCHIVE.includes(ext)) return "archive";
  return "document";
}

/** Short type label for lists: "MOV", "Folder", "Document". */
export function typeLabel(name: string, mime: string | null, isFolder = false): string {
  if (isFolder) return "Folder";
  const ext = extension(name);
  return ext ? ext.toUpperCase() : fileKind(name, mime) === "document" ? "File" : fileKind(name, mime);
}
