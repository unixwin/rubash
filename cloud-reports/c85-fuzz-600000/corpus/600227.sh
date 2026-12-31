x=b
(
  set -m
  (
    (( $# == 0 )) && {
      set -E
      trap 'echo "ERR:$?:$x"' ERR
      {
        read -r v
        (( n+=1 ))
        printf '%s\0' "5:$x:$i:$j"
        :
      } 3>&1 >out 2>&3 <<<"in-$x"
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
      trap - ERR
    } || echo "fallback:$?"
  ) &
  wait -f %+
  echo "wait:$?"
)
