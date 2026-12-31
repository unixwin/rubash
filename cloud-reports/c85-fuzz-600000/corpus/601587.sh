x=by
outer() {
  local x=$1
  inner() {
    local v=$x
    trap 'echo "EXIT:$?:$x" >&2' EXIT
    for i in 1 2 3; do
      v=$(
        case "$x$i" in
          a*|b*)
            (
              (
                (( n+=1 ))
                printf '%s\0' "83:$x:$1:$#" >&2
                echo "err:$x" >&2
                exit "$?"
              ) &
              wait -n -p who
              echo "wait:$?:${who:+set}"
            )
          ;;&
          b*|*a) echo "also:$?:$x" ;&
          *) echo "other:$x" ;;
        esac
      )
      echo "sub:$?:$v"
      if (( i == 2 )); then continue; fi
      :
    done
    return "$?"
  }
  inner b && echo "yes:$x"
  echo "fn:$?:$x"
}
outer "$x" b
