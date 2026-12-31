x=b
outer() {
  local x=$1
  inner() {
    local x=$1
    case "$x" in
      a|b?)
        if (( $# == 0 )); then
          printf '%s\0' "57:$x:$1:$#" >&2
          (( n % 2 ))
        else
          echo "no:$x"
        fi
      ;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
    return "$?"
  }
  inner "$@" && echo "yes:$x"
  echo "fn:$?:$x"
}
outer ab "$x"
exit "$?"
