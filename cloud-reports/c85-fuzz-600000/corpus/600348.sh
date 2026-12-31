x=ax
(
  set -m
  (
    outer() {
      local x=$1
      inner() {
        local v=$x
        {
          read -r v
          v=$(
            (( n+=1 ))
            printf '%s\0' "68:$x:$v" >&2
            (exit 4)
          )
          echo "sub:$?:$v"
        } >out 2>&1 <<<"in-$x"
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
      }
      ! inner a "$x"
      echo "fn:$?:$x"
    }
    outer ab "$x"
    exit 0
  ) &
  wait %1
  echo "wait:$?"
)
