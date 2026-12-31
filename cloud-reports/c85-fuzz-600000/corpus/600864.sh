x=ab
outer() {
  local x=$1
  inner() {
    local -i n=$#
    (
      (
        case "$x$1" in
          a|b?)
            (( n+=1 ))
            printf '%s\n' "66:$x:$v"
            (( n % 2 ))
          ;;
          b*|*a) echo "also:$?:$x" ;&
          *) echo "other:$x" ;;
        esac
        exit "$?"
      ) &
      wait
      echo "wait:$?"
    )
    return 0
  }
  inner "$@" && echo "yes:$x"
  echo "fn:$?:$x"
}
outer "$x" b
