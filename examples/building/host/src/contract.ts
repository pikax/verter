// Every line below `@ts-expect-error` must be a type error: `tsc` fails when
// the declarations of the package let one pass.
import { ChoiceList, NumberField } from "@verter-examples/building-component-package";
import { h } from "vue";

h(NumberField, { label: "Width", value: 2 });
// @ts-expect-error `value` is a number
h(NumberField, { label: "Width", value: "2" });
// @ts-expect-error `label` is required
h(NumberField, { value: 2 });
// @ts-expect-error the event carries `{ previous, next }`
h(NumberField, { label: "Width", value: 2, onChange: (change: string) => change });
// @ts-expect-error every item has a numeric `id`
h(ChoiceList<{ id: string }>, { items: [] });

export const slot = (field: InstanceType<typeof NumberField>) => {
  field.$slots.hint?.({ value: 1 });
  // @ts-expect-error the slot receives a number
  field.$slots.hint?.({ value: "1" });
};
