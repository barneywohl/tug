// Each phase is an explicit opt-in in both development and packaged builds.
export const invitationEnabled = () => import.meta.env.VITE_HB_TUG_IMMERSIVE_P3 === '1';
export const teamProjectEnabled = () => import.meta.env.VITE_HB_TUG_IMMERSIVE_P4 === '1';
export const taskBoardEnabled = () => import.meta.env.VITE_HB_TUG_IMMERSIVE_P5 === '1';
