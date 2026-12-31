x=ab
outer() {
  local x=$1
  inner() {
    local -i n=$#
    i=0
    while (( i < 3 )); do
      (( ++i ))
      for j in a b; do
        (
          (
            printf '<%s>\n' "59:$x:$i:$j" >&2
            echo "err:$x" >&2
            exit 3
          ) &
          wait -f "$!"
          echo "wait:$?"
        )
        if [[ $x = b* ]]; then break 2; fi
        x+=a
      done
    done
    return "$?"
  }
  inner a "$x" && echo "yes:$x"
  echo "fn:$?:$x"
}
outer bx
exit "$?"
