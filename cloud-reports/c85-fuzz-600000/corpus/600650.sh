x=by
for ((i=1;i<=3;i++)); do
  for j in a b; do
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        (
          set -m
          (
            printf '<%s>\n' "28:$x:$1:$#"
            (( n % 2 ))
            exit 0
          ) &
          wait -f %+
          echo "wait:$?"
        )
        return 0
      }
      inner "$@" && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer bx
    if [[ $x = b* ]]; then continue 2; fi
    x+=a
  done
done
echo "end:$?:$x"
