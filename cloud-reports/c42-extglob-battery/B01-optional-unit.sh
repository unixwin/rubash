shopt -s extglob
for v in volt microvolt micro microvolts ''
do
    case $v in
        ?(micro)volt) printf Y ;;
        *) printf n ;;
    esac
done
printf '\n'
