use candid::{CandidType, Deserialize, Principal};
use ic_cdk::api::{caller, time};
use ic_cdk_macros::{init, pre_upgrade, post_upgrade, query, update};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

// ----------------------------
// Types
// ----------------------------

#[derive(Clone, CandidType, Deserialize, Default)]
struct Profile {
    display_name: String,
    bio: String,
    joined_ns: u64,
}

#[derive(Clone, CandidType, Deserialize)]
struct Post {
    id: u64,
    author: Principal,
    content: String,
    created_ns: u64,
}

#[derive(Clone, CandidType, Deserialize)]
struct Comment {
    id: u64,
    post_id: u64,
    author: Principal,
    text: String,
    created_ns: u64,
}

#[derive(Clone, CandidType, Deserialize, Default)]
struct State {
    next_post_id: u64,
    next_comment_id: u64,

    // Core storage
    posts: BTreeMap<u64, Post>,                    // post_id -> Post
    user_posts: BTreeMap<Principal, Vec<u64>>,     // user -> post_ids (newest last)

    comments: BTreeMap<u64, Vec<Comment>>,         // post_id -> comments (newest last)
    likes: BTreeMap<u64, BTreeSet<Principal>>,     // post_id -> distinct likers

    profiles: BTreeMap<Principal, Profile>,        // user -> profile
    following: BTreeMap<Principal, BTreeSet<Principal>>, // user -> set of who they follow
    followers: BTreeMap<Principal, BTreeSet<Principal>>, // user -> set of followers
    users: BTreeSet<Principal>,                    // known users
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

// DTOs for queries
#[derive(CandidType, Deserialize)]
struct PostView {
    id: u64,
    author: Principal,
    content: String,
    created_ns: u64,
    like_count: u64,
    comment_count: u64,
}

// ----------------------------
// Lifecycle
// ----------------------------

#[init]
fn init() {
    ic_cdk::println!("🚀 On-Chain Social Network initialized");
}

#[pre_upgrade]
fn pre_upgrade() {
    STATE.with(|s| {
        let state = s.borrow().clone();
        candid::encode_one(state)
            .and_then(|bytes| ic_cdk::storage::stable_save((bytes,)))
            .unwrap_or_else(|e| ic_cdk::trap(&format!("pre_upgrade failed: {e}")));
    });
}

#[post_upgrade]
fn post_upgrade() {
    let (bytes,): (Vec<u8>,) = ic_cdk::storage::stable_restore()
        .unwrap_or_else(|_| (Vec::new(),));
    if bytes.is_empty() {
        return;
    }
    let restored: State = candid::decode_one(&bytes)
        .unwrap_or_else(|e| ic_cdk::trap(&format!("post_upgrade decode failed: {e}")));
    STATE.with(|s| *s.borrow_mut() = restored);
}

// ----------------------------
// Helpers
// ----------------------------

fn ensure_user_present(p: Principal) {
    STATE.with(|s| {
        let mut st = s.borrow_mut();
        if !st.users.contains(&p) {
            st.users.insert(p);
            st.profiles.entry(p).or_insert(Profile {
                display_name: format!("user-{}", &p.to_text()[..8]),
                bio: "".into(),
                joined_ns: time(),
            });
        }
    });
}

// ----------------------------
// Updates
// ----------------------------

#[update]
fn register_profile(display_name: String, bio: String) {
    let me = caller();
    ensure_user_present(me);
    STATE.with(|s| {
        let mut st = s.borrow_mut();
        st.profiles.insert(me, Profile {
            display_name,
            bio,
            joined_ns: st.profiles.get(&me).map(|p| p.joined_ns).unwrap_or(time()),
        });
    });
}

#[update]
fn follow(user: Principal) -> Result<String, String> {
    let me = caller();
    if user == me {
        return Err("You cannot follow yourself".into());
    }
    ensure_user_present(me);
    ensure_user_present(user);

    STATE.with(|s| {
        let mut st = s.borrow_mut();
        st.following.entry(me).or_default().insert(user);
        st.followers.entry(user).or_default().insert(me);
        Ok(format!("Now following {}", user))
    })
}

#[update]
fn unfollow(user: Principal) -> Result<String, String> {
    let me = caller();
    STATE.with(|s| {
        let mut st = s.borrow_mut();
        if let Some(set) = st.following.get_mut(&me) {
            set.remove(&user);
        }
        if let Some(set) = st.followers.get_mut(&user) {
            set.remove(&me);
        }
        Ok("Unfollowed".into())
    })
}

#[update]
fn create_post(content: String) -> Result<u64, String> {
    let me = caller();
    if content.trim().is_empty() {
        return Err("Content cannot be empty".into());
    }
    ensure_user_present(me);

    STATE.with(|s| {
        let mut st = s.borrow_mut();
        st.next_post_id += 1;
        let post = Post {
            id: st.next_post_id,
            author: me,
            content,
            created_ns: time(),
        };
        st.user_posts.entry(me).or_default().push(post.id);
        st.posts.insert(post.id, post);
        Ok(st.next_post_id)
    })
}

#[update]
fn like_post(post_id: u64) -> Result<String, String> {
    let me = caller();
    STATE.with(|s| {
        let mut st = s.borrow_mut();
        if !st.posts.contains_key(&post_id) {
            return Err("Post not found".into());
        }
        st.likes.entry(post_id).or_default().insert(me);
        Ok("Liked".into())
    })
}

#[update]
fn unlike_post(post_id: u64) -> Result<String, String> {
    let me = caller();
    STATE.with(|s| {
        let mut st = s.borrow_mut();
        if let Some(set) = st.likes.get_mut(&post_id) {
            set.remove(&me);
        }
        Ok("Unliked".into())
    })
}

#[update]
fn add_comment(post_id: u64, text: String) -> Result<u64, String> {
    let me = caller();
    if text.trim().is_empty() {
        return Err("Comment cannot be empty".into());
    }
    STATE.with(|s| {
        let mut st = s.borrow_mut();
        if !st.posts.contains_key(&post_id) {
            return Err("Post not found".into());
        }
        st.next_comment_id += 1;
        let c = Comment {
            id: st.next_comment_id,
            post_id,
            author: me,
            text,
            created_ns: time(),
        };
        st.comments.entry(post_id).or_default().push(c);
        Ok(st.next_comment_id)
    })
}

// ----------------------------
// Queries
// ----------------------------

#[query]
fn get_profile(user: Principal) -> Option<Profile> {
    STATE.with(|s| s.borrow().profiles.get(&user).cloned())
}

#[query]
fn get_my_profile() -> Option<Profile> {
    let me = caller();
    STATE.with(|s| s.borrow().profiles.get(&me).cloned())
}

#[query]
fn get_post(post_id: u64) -> Option<PostView> {
    STATE.with(|s| {
        let st = s.borrow();
        let p = st.posts.get(&post_id)?;
        let like_count = st.likes.get(&post_id).map(|s| s.len() as u64).unwrap_or(0);
        let comment_count = st.comments.get(&post_id).map(|v| v.len() as u64).unwrap_or(0);
        Some(PostView {
            id: p.id,
            author: p.author,
            content: p.content.clone(),
            created_ns: p.created_ns,
            like_count,
            comment_count,
        })
    })
}

/// Global feed (newest first) with pagination
#[query]
fn feed(offset: u64, limit: u64) -> Vec<PostView> {
    STATE.with(|s| {
        let st = s.borrow();
        let mut ids: Vec<u64> = st.posts.keys().cloned().collect();
        ids.sort_by(|a, b| b.cmp(a)); // newest first (by id)

        let start = offset as usize;
        let end = start.saturating_add(limit as usize).min(ids.len());
        ids[start..end]
            .iter()
            .filter_map(|id| {
                let p = st.posts.get(id)?;
                let like_count = st.likes.get(id).map(|s| s.len() as u64).unwrap_or(0);
                let comment_count = st.comments.get(id).map(|v| v.len() as u64).unwrap_or(0);
                Some(PostView {
                    id: p.id,
                    author: p.author,
                    content: p.content.clone(),
                    created_ns: p.created_ns,
                    like_count,
                    comment_count,
                })
            })
            .collect()
    })
}

/// Personalized feed: posts from people I follow (newest first)
#[query]
fn my_feed(offset: u64, limit: u64) -> Vec<PostView> {
    let me = caller();
    STATE.with(|s| {
        let st = s.borrow();
        let following = st.following.get(&me).cloned().unwrap_or_default();
        let mut ids: Vec<u64> = following
            .iter()
            .flat_map(|u| st.user_posts.get(u).cloned().unwrap_or_default())
            .collect();
        ids.sort_by(|a, b| b.cmp(a));

        let start = offset as usize;
        let end = start.saturating_add(limit as usize).min(ids.len());
        ids[start..end]
            .iter()
            .filter_map(|id| {
                let p = st.posts.get(id)?;
                let like_count = st.likes.get(id).map(|s| s.len() as u64).unwrap_or(0);
                let comment_count = st.comments.get(id).map(|v| v.len() as u64).unwrap_or(0);
                Some(PostView {
                    id: p.id,
                    author: p.author,
                    content: p.content.clone(),
                    created_ns: p.created_ns,
                    like_count,
                    comment_count,
                })
            })
            .collect()
    })
}

#[query]
fn post_comments(post_id: u64, offset: u64, limit: u64) -> Vec<Comment> {
    STATE.with(|s| {
        let st = s.borrow();
        let all = st.comments.get(&post_id).cloned().unwrap_or_default();
        let start = offset as usize;
        let end = start.saturating_add(limit as usize).min(all.len());
        all[start..end].to_vec()
    })
}

#[query]
fn get_user_posts(user: Principal, offset: u64, limit: u64) -> Vec<PostView> {
    STATE.with(|s| {
        let st = s.borrow();
        let mut ids = st.user_posts.get(&user).cloned().unwrap_or_default();
        ids.sort_by(|a, b| b.cmp(a));
        let start = offset as usize;
        let end = start.saturating_add(limit as usize).min(ids.len());
        ids[start..end]
            .iter()
            .filter_map(|id| {
                let p = st.posts.get(id)?;
                let like_count = st.likes.get(id).map(|s| s.len() as u64).unwrap_or(0);
                let comment_count = st.comments.get(id).map(|v| v.len() as u64).unwrap_or(0);
                Some(PostView {
                    id: p.id,
                    author: p.author,
                    content: p.content.clone(),
                    created_ns: p.created_ns,
                    like_count,
                    comment_count,
                })
            })
            .collect()
    })
}

#[query]
fn counts(user: Principal) -> (u64, u64, u64) {
    STATE.with(|s| {
        let st = s.borrow();
        let posts = st.user_posts.get(&user).map(|v| v.len() as u64).unwrap_or(0);
        let following = st.following.get(&user).map(|v| v.len() as u64).unwrap_or(0);
        let followers = st.followers.get(&user).map(|v| v.len() as u64).unwrap_or(0);
        (posts, following, followers)
    })
}

#[query]
fn list_users(offset: u64, limit: u64) -> Vec<Principal> {
    STATE.with(|s| {
        let st = s.borrow();
        let mut all: Vec<Principal> = st.users.iter().cloned().collect();
        all.sort_by(|a, b| a.to_text().cmp(&b.to_text()));
        let start = offset as usize;
        let end = start.saturating_add(limit as usize).min(all.len());
        all[start..end].to_vec()
    })
}

// Export Candid
ic_cdk::export_candid!();
