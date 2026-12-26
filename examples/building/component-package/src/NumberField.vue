<script setup lang="ts">
import type { NumberFieldChange } from "./types";

const {
  label,
  value,
  step = 1,
} = defineProps<{
  label: string;
  value: number;
  step?: number;
}>();
const emit = defineEmits<{ change: [change: NumberFieldChange] }>();
defineSlots<{ hint?: (props: { value: number }) => unknown }>();

function increase() {
  emit("change", { previous: value, next: value + step });
}
</script>

<template>
  <div class="number-field">
    <span class="label">{{ label }}: {{ value }}</span>
    <button type="button" @click="increase">Increase</button>
    <slot name="hint" :value="value" />
  </div>
</template>

<style scoped>
.number-field {
  color: rgb(10, 20, 30);
}
</style>
