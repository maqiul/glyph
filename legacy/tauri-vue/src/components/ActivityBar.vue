<script setup lang="ts">
import { useI18n } from 'vue-i18n'
import { TOOLS } from '../tools'
import { useSettingsStore, type ActiveTool } from '../stores/settings'
import { savePersisted } from '../stores/persistent'

const { t } = useI18n()
const settings = useSettingsStore()

function select(id: ActiveTool) {
  if (settings.activeTool !== id) {
    settings.setActiveTool(id)
    savePersisted()
  }
}

function toggleExpand() {
  settings.setSidebarExpanded(!settings.sidebarExpanded)
  savePersisted()
}
</script>

<template>
  <nav class="activity-bar" :class="{ collapsed: !settings.sidebarExpanded }">
    <button
      v-for="tool in TOOLS"
      :key="tool.id"
      class="ab-item"
      :class="{ active: settings.activeTool === tool.id }"
      :title="t(tool.labelKey)"
      @click="select(tool.id)"
    >
      <svg
        width="20"
        height="20"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        stroke-width="1.6"
        stroke-linecap="round"
        stroke-linejoin="round"
      >
        <path :d="tool.icon" />
      </svg>
      <span v-if="settings.sidebarExpanded" class="ab-label">{{ t(tool.labelKey) }}</span>
    </button>

    <button
      class="ab-item ab-toggle"
      :title="t(settings.sidebarExpanded ? 'nav.collapse' : 'nav.expand')"
      @click="toggleExpand"
    >
      <svg
        width="20"
        height="20"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        stroke-width="1.6"
        stroke-linecap="round"
        stroke-linejoin="round"
      >
        <path d="M4 5h16v14H4z M9 5v14" />
        <path v-if="settings.sidebarExpanded" d="M14.5 10l-2 2 2 2" />
        <path v-else d="M11.5 10l2 2-2 2" />
      </svg>
      <span v-if="settings.sidebarExpanded" class="ab-label">{{ t('nav.collapse') }}</span>
    </button>
  </nav>
</template>

<style scoped>
.activity-bar {
  width: 136px;
  display: flex;
  flex-direction: column;
  align-items: stretch;
  gap: 2px;
  padding: 8px;
  background: var(--surface);
  border-right: 1px solid var(--border);
  flex-shrink: 0;
  overflow-x: hidden;
  overflow-y: auto;
  transition: width 0.18s ease;
}

.activity-bar.collapsed {
  width: 48px;
  align-items: center;
  padding: 8px 5px;
  gap: 4px;
}

.ab-item {
  width: 100%;
  height: 36px;
  display: flex;
  align-items: center;
  justify-content: flex-start;
  gap: 10px;
  padding: 0 10px;
  border: 0;
  background: transparent;
  color: var(--text-muted);
  border-radius: 8px;
  cursor: pointer;
  position: relative;
  transition: all 0.15s ease;
  flex-shrink: 0;
  font-size: 12.5px;
  text-align: left;
}

.ab-item svg {
  flex-shrink: 0;
}

.collapsed .ab-item {
  width: 38px;
  height: 38px;
  justify-content: center;
  padding: 0;
}

.ab-label {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.ab-toggle {
  margin-top: auto;
}

.ab-item:hover {
  background: var(--surface-hover);
  color: var(--text);
}

.ab-item.active {
  color: var(--accent);
  background: var(--surface-hover);
}

.ab-item.active::before {
  content: '';
  position: absolute;
  left: -8px;
  top: 8px;
  bottom: 8px;
  width: 3px;
  border-radius: 0 2px 2px 0;
  background: var(--accent);
}

.collapsed .ab-item.active::before {
  left: -5px;
}
</style>
