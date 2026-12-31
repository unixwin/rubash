trap 'echo inner=$BASH_TRAPSIG' USR2
trap 'echo before=$BASH_TRAPSIG; kill -USR2 $$; echo after=$BASH_TRAPSIG' USR1
kill -USR1 $$
echo top=${BASH_TRAPSIG-unset}
