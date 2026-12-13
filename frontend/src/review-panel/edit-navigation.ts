// The mounted Review panel owns the active buffer. Conversation navigation
// consults it before changing the session and unmounting that panel.
let guard: (() => boolean)|undefined;

export function guardReviewNavigation(check:() => boolean) {
 guard = check;
 return () => {if (guard === check) guard = undefined;};
}

export function canLeaveReview() {
 return guard?.() ?? true;
}
