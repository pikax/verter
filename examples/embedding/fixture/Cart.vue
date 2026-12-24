<script setup lang="ts">
import { computed } from "vue";
import CartLine from "./CartLine.vue";
import type { Item } from "./types";

const props = withDefaults(defineProps<{ items: Item[]; currency?: string }>(), {
  currency: "EUR",
});
const emit = defineEmits<{ remove: [id: string] }>();
const note = defineModel<string>("note");

const total = computed(() => props.items.reduce((sum, item) => sum + item.price, 0));
</script>

<template>
  <CartLine
    v-for="item in items"
    :key="item.id"
    :item="item"
    @remove="emit('remove', item.id)"
  >
    <template #price="{ amount }">{{ amount }} {{ currency }}</template>
  </CartLine>
  <input v-model="note" />
  <p>{{ total }} {{ discount }}</p>
  <slot name="footer" :total="total" />
</template>
