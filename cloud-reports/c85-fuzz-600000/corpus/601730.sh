x=a
(
  set -m
  (
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        {
          read -r v
          printf '%s\0' "94:$x:$i:$j"
          echo "err:$x" >&2
        } 3>&1 >out 2>&3 <<<"in-$x"
        echo "fd:$?"
        cat out
      }
      inner a "$x"
      echo "fn:$?:$x"
    }
    outer "$x" b
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
