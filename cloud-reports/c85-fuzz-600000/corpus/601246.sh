x=ax
trap 'echo "EXIT:$?:$x"' EXIT
{
  outer() {
    local x=$1
    inner() {
      local x=$1
      case "$x" in
        a*)
          {
            for i in 1 2 3; do
              printf '%s\n' "56:$?:$x"
              echo "err:$x" >&2
              if (( i > 1 )); then break; fi
              :
            done
          } >out 2>&1
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
        ;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
      return "$?"
    }
    inner "$x" next || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer "$x" b
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
exit "$?"
