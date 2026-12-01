/** A successful native removal has no download://job event. */
export const DOWNLOAD_DELETED = "hb:download-deleted";
export function notifyDownloadDeleted(id: string) {
  window.dispatchEvent(new CustomEvent(DOWNLOAD_DELETED, { detail: id }));
}
