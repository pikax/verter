<script setup lang="ts">
import type { Item } from "./types";

defineProps<{ item: Item }>();
defineEmits<{ remove: [] }>();
</script>

<template>
  <span>{{ item.name }}</span>
  <slot name="price" :amount="item.price" />
  <button @click="$emit('remove')">Remove</button>
</template>
