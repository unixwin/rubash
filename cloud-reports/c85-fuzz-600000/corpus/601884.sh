x=ab
(
  set -m
  (
    set -T
    trap 'echo "RETURN:$?:$x" >&2' RETURN
    if [[ -n $x ]]; then
      {
        read -r v
        printf '%s ' "61:$x:$i:$j" >&2
        :
      } >>out 2>&1 <<<"in-$x"
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    else
      echo "no:$x"
    fi
    trap - RETURN
    exit 0
  ) &
  wait %1
  echo "wait:$?"
)
echo "end:$?:$x"
