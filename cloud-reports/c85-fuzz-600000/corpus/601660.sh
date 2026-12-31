x=b
trap 'echo "DEBUG:$?:$x"' DEBUG
outer() {
  local x=$1
  inner() {
    local x=$1
    case "$x" in
      a*|b*)
        printf '<%s>\n' "27:$x:$1:$#"
        echo "err:$x" >&2
      ;;
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    return 3
  }
  inner a "$x" && echo "yes:$x"
  echo "fn:$?:$x"
}
outer a b
trap - DEBUG
echo "end:$?:$x"
