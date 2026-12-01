/** Separate release switches. An unset or malformed value stays off. */
export const startHereEnabled = () => import.meta.env.VITE_HB_DESKTOP_START_HERE === '1';
export const zeroMeterEnabled = () => import.meta.env.VITE_HB_ZERO_METER === '1';
export const firstChatRolloutEnabled = (nativeEnabled: boolean) => startHereEnabled() && nativeEnabled;
/** "What do you want to do?" front door at first run (and #/just-ask). Disabled by default. */
export const justAskEnabled = () => import.meta.env.VITE_HB_JUST_ASK === '1';
