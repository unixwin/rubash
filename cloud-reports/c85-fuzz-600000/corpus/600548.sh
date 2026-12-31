x=ab
outer() {
  local x=$1
  inner() {
    local x=$1
    case "$x" in
      [ab]*)
        if [[ $x = a* ]]; then
          v=$(
            (
              (
                x+=z
                printf '%s\0' "69:$x:$v" >&2
                (( n % 2 ))
              ) &
              wait -n -p who
              echo "wait:$?:${who:+set}"
            )
          )
          echo "sub:$?:$v"
        else
          echo "no:$x"
        fi
      ;;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
  }
  inner a "$x"
  echo "fn:$?:$x"
}
outer a b
