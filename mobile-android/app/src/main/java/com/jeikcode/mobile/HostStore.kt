package com.jeikcode.mobile

import android.content.Context
import org.json.JSONArray
import org.json.JSONObject
import java.util.UUID

class HostStore(context: Context) {
    private val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)

    fun listHosts(): List<HostEntry> {
        val raw = prefs.getString(KEY_HOSTS, null) ?: return emptyList()
        return runCatching {
            val array = JSONArray(raw)
            buildList {
                for (i in 0 until array.length()) {
                    val item = array.optJSONObject(i) ?: continue
                    val id = item.optString("id").takeIf { it.isNotBlank() } ?: continue
                    val url = item.optString("url").takeIf { it.isNotBlank() } ?: continue
                    val label = item.optString("label").ifBlank { HostModels.defaultLabelForUrl(url) }
                    val lastUsedAt = item.optLong("lastUsedAt", 0L)
                    add(HostEntry(id = id, label = label, url = url, lastUsedAt = lastUsedAt))
                }
            }.sortedByDescending { it.lastUsedAt }
        }.getOrDefault(emptyList())
    }

    fun upsertHost(url: String, customLabel: String?): HostEntry {
        val now = System.currentTimeMillis()
        val current = listHosts().toMutableList()
        val existingIdx = current.indexOfFirst { it.url.equals(url, ignoreCase = true) }
        val resolvedLabel = customLabel?.trim()?.takeIf { it.isNotEmpty() }
            ?: current.getOrNull(existingIdx)?.label
            ?: HostModels.defaultLabelForUrl(url)
        val entry = if (existingIdx >= 0) {
            current[existingIdx].copy(label = resolvedLabel, url = url, lastUsedAt = now).also {
                current[existingIdx] = it
            }
        } else {
            HostEntry(
                id = UUID.randomUUID().toString(),
                label = resolvedLabel,
                url = url,
                lastUsedAt = now,
            ).also { current.add(0, it) }
        }
        saveHosts(current.sortedByDescending { it.lastUsedAt })
        prefs.edit().putString(KEY_LAST_HOST_ID, entry.id).apply()
        return entry
    }

    fun deleteHost(id: String) {
        val updated = listHosts().filterNot { it.id == id }
        saveHosts(updated)
        if (prefs.getString(KEY_LAST_HOST_ID, null) == id) {
            prefs.edit().remove(KEY_LAST_HOST_ID).apply()
        }
    }

    private fun saveHosts(hosts: List<HostEntry>) {
        val array = JSONArray()
        for (host in hosts) {
            array.put(
                JSONObject()
                    .put("id", host.id)
                    .put("label", host.label)
                    .put("url", host.url)
                    .put("lastUsedAt", host.lastUsedAt),
            )
        }
        prefs.edit().putString(KEY_HOSTS, array.toString()).apply()
    }

    companion object {
        private const val PREFS_NAME = "jeikcode_hosts"
        private const val KEY_HOSTS = "hosts"
        private const val KEY_LAST_HOST_ID = "last_host_id"
    }
}
