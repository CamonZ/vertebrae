export const REVIEWS_PATH = "/reviews";
export const NEW_REVIEW_PATH = "/reviews/new";
/** Whether a page shows the reviews or one of them, and not New review. */
export const showsReviews = (pathname: string) =>
  (pathname === REVIEWS_PATH || pathname.startsWith(`${REVIEWS_PATH}/`)) && pathname !== NEW_REVIEW_PATH;
export const reviewPath = (reviewId: string) => `${REVIEWS_PATH}/${reviewId}`;
