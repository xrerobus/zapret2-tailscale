export const modes = ['auto','winter','spring','summer','autumn','off'] as const;
export type Mode = typeof modes[number];
export function seasonFor(month: number) {
  return (['winter','spring','summer','autumn'] as const)[Math.floor(((month + 1) % 12) / 3)];
}
export function readSeason(value: string | null): Mode {
  return modes.find(m => m === value) ?? 'auto';
}
