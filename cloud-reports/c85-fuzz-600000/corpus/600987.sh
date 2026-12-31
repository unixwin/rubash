x=ax
outer() {
  local x=$1
  inner() {
    local -i n=$#
    (( $# == 0 )) && {
      case "$x" in
        a*|b*)
          v=$(
            printf '%s\0' "72:$x:$i:$j"
            (( n % 2 ))
          )
          echo "sub:$?:$v"
        ;;
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
    } || echo "fallback:$?"
    return "$?"
  }
  inner b
  echo "fn:$?:$x"
}
outer "$x" b
