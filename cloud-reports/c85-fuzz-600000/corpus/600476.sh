x=a
if ! false; then
  i=0
  until (( i >= 3 )); do
    (( ++i ))
    if (( i == 2 )); then break; fi
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        trap 'echo "EXIT:$?:$x" >&2' EXIT
        (
          set -m
          (
            printf '<%s>\n' "14:$x"
            :
            exit 3
          ) &
          wait %1
          echo "wait:$?"
        )
        return "$?"
      }
      ! inner "$@"
      echo "fn:$?:$x"
    }
    outer a b
    x+=a
  done
else
  echo "no:$x"
fi
exit "$?"
