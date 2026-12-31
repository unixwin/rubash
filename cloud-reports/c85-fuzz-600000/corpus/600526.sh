x=b
outer() {
  local x=$1
  inner() {
    local -i n=$#
    if [[ $x = a* ]]; then
      case "$x$i" in
        a|b?)
          (
            (
              x+=z
              printf '%s ' "11:$?:$x" >&2
              [[ $x = a* ]]
              exit "$?"
            ) &
            wait
            echo "wait:$?"
          )
        ;;
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
    else
      echo "no:$x"
    fi
    return "$?"
  }
  inner "$x" next && echo "yes:$x"
  echo "fn:$?:$x"
}
outer ab "$x"
