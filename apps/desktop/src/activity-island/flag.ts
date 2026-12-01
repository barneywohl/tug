/** Build opt-in only. No local storage or URL can turn this on in a release. */
export const tugIslandEnabled = () => import.meta.env.VITE_HB_TUG_ISLAND === "1";
