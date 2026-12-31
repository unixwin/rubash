trap 'echo child=$BASH_TRAPSIG' CHLD
trap 'echo before=$BASH_TRAPSIG; /bin/true; echo after=$BASH_TRAPSIG' USR1
kill -USR1 $$
echo top=${BASH_TRAPSIG-unset}
