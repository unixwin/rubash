x=ab
trap 'echo "DEBUG:$?:$x" >&2' DEBUG
outer() {
  local x=$1
  inner() {
    local -i n=$#
    case "$x" in
      a|b?)
        (( n+=1 ))
        printf '<%s>\n' "45:$x" >&2
        false
      ;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
    return 0
  }
  inner a "$x"
  echo "fn:$?:$x"
}
outer "$x" b
trap - DEBUG
exit "$?"
