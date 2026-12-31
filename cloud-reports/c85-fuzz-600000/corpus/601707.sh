x=by
(
  set -m
  (
    if [[ -n $x ]]; then
      outer() {
        local x=$1
        inner() {
          local x=$1
          printf '%s\0' "20:$x" >&2
          :
        }
        inner "$x" next || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer ab "$x"
    else
      echo "no:$x"
    fi
    exit 0
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
