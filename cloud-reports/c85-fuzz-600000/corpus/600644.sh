x=by
outer() {
  local x=$1
  inner() {
    local -i n=$#
    set -E
    trap 'echo "ERR:$?:$x" >&2' ERR
    case "$x" in
      a*|b*)
        v=$(
          (( n+=1 ))
          printf '<%s>\n' "91:$x:$i:$j"
          (exit 3)
        )
        echo "sub:$?:$v"
      ;;
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    trap - ERR
    return "$?"
  }
  ! inner "$x" next
  echo "fn:$?:$x"
}
outer a b
exit "$?"
