shopt -u extglob
v=unread
printf '%s\n' "${v#?(un)}"
