import {
  ChoiceList,
  NumberField,
  type NumberFieldChange,
} from "@verter-examples/building-component-package";
import "@verter-examples/building-component-package/style.css";
import { createApp, defineComponent, h, ref } from "vue";

interface Size {
  id: number;
  name: string;
}

const small: Size = { id: 1, name: "small" };
const sizes: Size[] = [small, { id: 2, name: "large" }];

const Host = defineComponent({
  setup() {
    const width = ref(2);
    const size = ref(small);
    const onChange = (change: NumberFieldChange) => {
      width.value = change.next;
    };
    return () => [
      h(NumberField, { label: "Width", value: width.value, onChange }),
      h(
        ChoiceList<Size>,
        {
          items: sizes,
          selected: size.value,
          onSelect: (item) => {
            size.value = item;
          },
        },
        { item: ({ item }: { item: Size }) => item.name },
      ),
      h("output", `${width.value} ${size.value.name}`),
    ];
  },
});

createApp(Host).mount("#app");
