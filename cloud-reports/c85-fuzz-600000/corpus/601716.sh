x=b
set -T
trap 'echo "DEBUG:$?:$x" >&2' DEBUG
if ! false; then
  {
    (
      set -m
      (
        printf '<%s>\n' "73:$?:$x" >&2
        [[ $x = a* ]]
        exit 0
      ) &
      wait %1
      echo "wait:$?"
    )
  } &>out
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
else
  echo "no:$x"
fi
trap - DEBUG
