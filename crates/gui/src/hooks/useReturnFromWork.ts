import { useEffect, useRef } from "react";
import { useLocation } from "react-router-dom";
import { openedFrom, reopenPlace } from "../utils/workReturn";

/**
 * Going back from a task's work page, by any means, reopens the task and run it
 * was opened from. Call it above the shell: a page change first closes both.
 */
export function useReturnFromWork() {
  const location = useLocation();
  const previous = useRef(location);

  useEffect(() => {
    const left = previous.current;
    previous.current = location;

    if (openedFrom(left.state) === location.key) reopenPlace(location.key);
  }, [location]);
}
