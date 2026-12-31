x=by
outer() {
  local x=$1
  inner() {
    local -i n=$#
    (
      set -m
      (
        if (( $# == 0 )); then
          i=0
          until (( i >= 2 )); do
            (( ++i ))
            for j in a b; do
              x+=a
              v=$(
                x+=z
                printf '<%s>\n' "52:$?:$x" >&2
                (exit 4)
              )
              echo "sub:$?:$v"
              if [[ $x = b* ]]; then break 2; fi
            done
          done
        else
          echo "no:$x"
        fi
        exit "$?"
      ) &
      wait -f %+
      echo "wait:$?"
    )
    return 0
  }
  inner b || echo "caught:$?"
  echo "fn:$?:$x"
}
outer "$x" b
exit "$?"
