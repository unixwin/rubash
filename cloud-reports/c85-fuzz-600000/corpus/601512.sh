x=by
(
  set -m
  (
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        {
          case "$x" in
            a|b?)
              v=$(
                printf '%s\0' "49:$?:$x"
                false
              )
              echo "sub:$?:$v"
            ;;&
            b*|*a) echo "also:$?:$x" ;&
            *) echo "other:$x" ;;
          esac
        } &>out
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
      }
      inner b
      echo "fn:$?:$x"
    }
    outer "$x" b
    exit "$?"
  ) &
  wait -f %+
  echo "wait:$?"
)
