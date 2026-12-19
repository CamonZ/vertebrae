const asRecord = (value: unknown): Record<string, unknown> | undefined =>
  typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : undefined;

export function recoveredSpeedTier(status: unknown): string | undefined {
  const record = asRecord(status);
  const tier = record?.requested ?? record?.active;
  return tier === "fast" || tier === "default" ? tier : undefined;
}

function speedTierFromLine(line: string, providerResumeId: string | null | undefined): string | undefined {
  try {
    const event = asRecord(JSON.parse(line));
    const data = asRecord(event?.data);
    if (event?.version !== 1 || event.type !== "session_started" || !data || data.provider_resume_id !== providerResumeId) {
      return undefined;
    }
    return recoveredSpeedTier(data.speed_tier_status);
  } catch {
    return undefined;
  }
}

export function replaySpeedTier(lines: string[], providerResumeId: string | null | undefined): string | undefined {
  for (let i = lines.length - 1; i >= 0; i -= 1) {
    const line = lines.at(i);
    if (!line) continue;
    const tier = speedTierFromLine(line, providerResumeId);
    if (tier !== undefined) return tier;
  }
  return undefined;
}
