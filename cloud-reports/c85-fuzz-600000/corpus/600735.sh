x=ab
(
  (
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        case "$x" in
          a*)
            {
              read -r v
              (( n+=1 ))
              printf '%s\0' "87:$x:$i:$j" >&2
              [[ $x = a* ]]
            } >>out 2>&1 <<<"in-$x"
            echo "fd:$?"
            cat out
          ;;
          b*|*a) echo "also:$?:$x" ;&
          *) echo "other:$x" ;;
        esac
      }
      inner "$@" && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer a b
    exit 3
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
