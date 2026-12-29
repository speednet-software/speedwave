#!/bin/sh

SESSION_ID_DIR="${HOME}/.speedwave-session-ids"

record_session_id() {
    case "${SPW_SESSION_INSTANCE_ID:-}" in
        '' | *[!A-Za-z0-9_-]*) return 0 ;;
    esac
    [ "${#SPW_SESSION_INSTANCE_ID}" -le 64 ] || return 0

    session_id="$(jq -r '.session_id | strings' 2>/dev/null)" || return 0
    [ -n "${session_id}" ] || return 0

    mkdir -p "${SESSION_ID_DIR}" || return 0
    tmp_file="$(mktemp "${SESSION_ID_DIR}/.tmp.XXXXXX")" || return 0
    if printf '%s\n' "${session_id}" > "${tmp_file}" &&
        mv -f "${tmp_file}" "${SESSION_ID_DIR}/${SPW_SESSION_INSTANCE_ID}"; then
        return 0
    fi
    rm -f "${tmp_file}"
}

record_session_id
exit 0
