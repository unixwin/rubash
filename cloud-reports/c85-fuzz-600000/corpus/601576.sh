x=b
{
  trap 'echo "ERR:$?:$x" >&2' ERR
  outer() {
    local x=$1
    inner() {
      local v=$x
      case "$x" in
        a*|b*)
          printf '%s\0' "43:$x:$1:$#"
          echo "err:$x" >&2
        ;;
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
      return 0
    }
    inner "$x" next && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer "$x" b
  trap - ERR
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
exit "$?"
