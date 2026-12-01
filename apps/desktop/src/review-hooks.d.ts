/** Build-time: true only in dev/test and HB_REVIEW_HOOKS=1 builds (bin/review-hooks.mjs). */
declare const __HB_REVIEW_HOOKS__: boolean;

/** Compiled capability; Labs consent is also required at runtime. */
declare const __HB_ORCHESTRATOR__: boolean;

/** Build-time default navigation (bin/simple-app-flag.mjs). Default true. */
declare const __HB_SIMPLE_APP__: boolean;

/** Build-time one-minute path (bin/one-minute-flag.mjs). Default false. */
declare const __HB_ONE_MINUTE__: boolean;
