x=ab
outer() {
  local x=$1
  inner() {
    local -i n=$#
    for ((i=1;i<=3;i++)); do
      {
        read -r v
        case "$x$1" in
          a*|b*)
            (
              set -m
              (
                printf '%s ' "14:$x:$i:$j"
                :
                exit 0
              ) &
              wait %1
              echo "wait:$?"
            )
          ;&
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
      } 3>&1 >out 2>&3 <<<"in-$x"
      echo "fd:$?"
      cat out
      if [[ $x = b* ]]; then continue; fi
      :
    done
    return 3
  }
  inner a "$x" && echo "yes:$x"
  echo "fn:$?:$x"
}
outer bx
echo "end:$?:$x"
