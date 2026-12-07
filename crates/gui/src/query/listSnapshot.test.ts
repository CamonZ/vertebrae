import { expect, it } from "vitest";
import { queryClient } from "./queryClient";
import { markListChanged, readListSnapshot } from "./listSnapshot";
it("finishes a snapshot under sustained event traffic", async () => {
  const key = ["snapshot-under-load"];
  queryClient.setQueryData(key, 0);
  let calls = 0;
  try {
    expect(
      await readListSnapshot(key, new AbortController().signal, async () => {
        markListChanged(key);
        return ++calls;
      })
    ).toBe(3);
  } finally {
    queryClient.removeQueries({ queryKey: key });
  }
});
