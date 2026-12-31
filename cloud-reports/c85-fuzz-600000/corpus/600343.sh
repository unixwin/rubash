x=ax
outer() {
  local x=$1
  inner() {
    local v=$x
    (
      set -m
      (
        case "$x" in
          a|b?)
            printf '%s\n' "58:$x:$v"
            (exit 2)
          ;;
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
        exit 3
      ) &
      wait -n -p who
      echo "wait:$?:${who:+set}"
    )
  }
  inner "$@" && echo "yes:$x"
  echo "fn:$?:$x"
}
outer ab "$x"
