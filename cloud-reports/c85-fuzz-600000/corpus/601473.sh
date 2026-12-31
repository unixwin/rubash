x=ax
(
  (
    outer() {
      local x=$1
      inner() {
        local v=$x
        {
          case "$x" in
            a|b?)
              printf '%s\0' "75:$x:$i:$j"
              false
            ;;
            b*|*a) echo "also:$?:$x" ;;
            *) echo "other:$x" ;;
          esac
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        return 3
      }
      inner b
      echo "fn:$?:$x"
    }
    outer bx
    exit 0
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
