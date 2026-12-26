<script setup lang="ts" generic="T extends { id: number }">
defineProps<{ items: T[]; selected?: T }>();
const emit = defineEmits<{ select: [item: T] }>();
defineSlots<{ item(props: { item: T }): unknown }>();
</script>

<template>
  <ul class="choice-list">
    <li
      v-for="item in items"
      :key="item.id"
      :class="{ selected: selected?.id === item.id }"
      @click="emit('select', item)"
    >
      <slot name="item" :item="item" />
    </li>
  </ul>
</template>

<style scoped>
.selected {
  font-weight: 700;
}
</style>
