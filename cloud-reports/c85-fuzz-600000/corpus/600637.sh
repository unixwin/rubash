x=ax
{
  read -r v
  for ((i=1;i<=3;i++)); do
    if [[ $x = b* ]]; then break; fi
    v=$(
      (( $# == 0 )) && {
        outer() {
          local x=$1
          inner() {
            local v=$x
            (( n+=1 ))
            printf '%s\n' "92:$x" >&2
            (( n % 2 ))
            return 3
          }
          inner "$@"
          echo "fn:$?:$x"
        }
        outer ab "$x"
      } || echo "fallback:$?"
    )
    echo "sub:$?:$v"
    echo "iter:$?:$i"
  done
} 3>&1 >out 2>&3 <<<"in-$x"
echo "fd:$?"
cat out
exit "$?"
