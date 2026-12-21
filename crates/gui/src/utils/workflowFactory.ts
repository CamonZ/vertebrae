export type FactoryNamed = { factory_name?: string | null };

export type FactoryWorkflow = FactoryNamed & { id?: string | null };

export interface NoFactoryScope {
  readonly kind: "no-factory";
}

export const NO_FACTORY_SCOPE: NoFactoryScope = Object.freeze({ kind: "no-factory" });

export type FactoryFilterValue = string | null | NoFactoryScope;

export const isNoFactoryScope = (value: FactoryFilterValue): value is NoFactoryScope =>
  typeof value === "object" && value !== null;

export const factoryNames = (workflows: readonly FactoryNamed[]): string[] =>
  [...new Set(workflows.map((w) => w.factory_name).filter((n): n is string => !!n))].sort((a, b) => a.localeCompare(b));

export const hasNoFactory = (workflows: readonly FactoryNamed[]): boolean =>
  workflows.some((w) => w.factory_name == null);

export function factoryScopeExists(workflows: readonly FactoryNamed[], selectedFactory: FactoryFilterValue): boolean {
  if (selectedFactory === null) return true;
  return isNoFactoryScope(selectedFactory) ? hasNoFactory(workflows) : factoryNames(workflows).includes(selectedFactory);
}

export function matchesFactory(
  factoryName: string | null | undefined,
  selectedFactory: FactoryFilterValue
): boolean {
  if (selectedFactory === null) return true;
  return isNoFactoryScope(selectedFactory) ? factoryName == null : factoryName === selectedFactory;
}

export const factoryScopeOf = (factoryName: string | null | undefined): FactoryFilterValue =>
  factoryName ?? NO_FACTORY_SCOPE;

export const filterByFactory = <T extends FactoryNamed>(items: readonly T[], selectedFactory: FactoryFilterValue): T[] =>
  items.filter((item) => matchesFactory(item.factory_name, selectedFactory));
