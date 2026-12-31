x=by
{
  if ! false; then
    outer() {
      local x=$1
      inner() {
        local x=$1
        case "$x" in
          [ab]*)
            (
              (
                trap 'echo "ERR:$?:$x"' ERR
                x+=z
                printf '%s\0' "29:$?:$x"
                :
                trap - ERR
                exit "$?"
              ) &
              wait "$!"
              echo "wait:$?"
            )
          ;;
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
      }
      inner a "$x"
      echo "fn:$?:$x"
    }
    outer bx
  else
    echo "no:$x"
  fi
} >>out 2>&1
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
exit "$?"
