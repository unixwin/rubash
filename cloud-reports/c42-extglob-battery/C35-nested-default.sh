shopt -s extglob
unset part
v=vr-0005
printf '%s\n' "${part:-${v##@(vr|xr)-+(0)}}"
