const STAR_STATE = "tug.community.star.v1";

export function communityLinks({ repo, privacy } = {}) {
  if (!repo) return null;
  try {
    const source = new URL(repo);
    const legal = new URL(privacy);
    if (source.origin !== "https://github.com" || repo !== source.href
        || !/^\/[a-z\d][\w.-]*\/[a-z\d][\w.-]*$/i.test(source.pathname)
        || source.search || source.hash || source.username || source.password
        || legal.protocol !== "https:" || legal.username || legal.password
        || legal.search || legal.hash || legal.hostname === "localhost") return null;
    return { source: source.href, issues: source.href + "/issues/new/choose", privacy: legal.href };
  } catch {
    return null;
  }
}

export function claimStarCard(storage, answerId) {
  if (!answerId || answerId.length > 128) return false;
  try {
    const previous = JSON.parse(storage.getItem(STAR_STATE) ?? "[]");
    if (!Array.isArray(previous) || previous.length >= 3 || previous.includes(answerId)) return false;
    previous.push(answerId);
    storage.setItem(STAR_STATE, JSON.stringify(previous));
    return previous.length === 3;
  } catch {
    return false;
  }
}

export function rememberStarAction(storage, action) {
  if (!["star", "not-now", "never"].includes(action)) return;
  try { storage.setItem(STAR_STATE, JSON.stringify(action)); } catch { /* already claimed */ }
}
