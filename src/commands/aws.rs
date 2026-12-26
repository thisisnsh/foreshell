use super::completion::Input;
use crate::sources::tools::Resource;

pub(super) fn resource(i: &Input) -> Option<Resource> {
    (i.given.last() == Some(&"--profile")).then_some(Resource::Profiles)
}
