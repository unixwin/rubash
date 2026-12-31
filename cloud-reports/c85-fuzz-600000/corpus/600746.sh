x=a
{
  outer() {
    local x=$1
    inner() {
      local v=$x
      case "$x" in
        a*)
          (
            (
              printf '<%s>\n' "23:$x:$1:$#"
              false
              exit 0
            ) &
            wait "$!"
            echo "wait:$?"
          )
        ;&
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
      return 0
    }
    inner b && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer bx
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
