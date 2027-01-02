#import <UIKit/UIKit.h>
#import <PhotosUI/PhotosUI.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>

// GPUI's iOS path prompt is unavailable. Import a copy, never a security-scoped bookmark.
typedef void (*ImportResult)(void *, const void *, size_t, int);
@interface EImport : NSObject <UIDocumentPickerDelegate, PHPickerViewControllerDelegate, UIAdaptivePresentationControllerDelegate>
@property(nonatomic) void *context;
@property(nonatomic) ImportResult result;
@property(nonatomic) size_t limit;
@end

static EImport *active;
@implementation EImport
- (void)finish:(NSData *)data kind:(int)kind {
    if (active != self) return;
    ImportResult callback = self.result;
    void *context = self.context;
    active = nil;
    callback(context, data.bytes, data.length, kind);
}
- (void)documentPickerWasCancelled:(UIDocumentPickerViewController *)picker {
    [self finish:nil kind:0];
}
- (void)presentationControllerDidDismiss:(UIPresentationController *)controller {
    [self finish:nil kind:0];
}
- (NSData *)readCopy:(NSURL *)url {
    NSNumber *size = nil;
    if (!url.isFileURL || ![url getResourceValue:&size forKey:NSURLFileSizeKey error:NULL] || size.unsignedLongLongValue > self.limit) return nil;
    NSFileHandle *file = [NSFileHandle fileHandleForReadingFromURL:url error:NULL];
    NSData *data = [file readDataUpToLength:self.limit + 1 error:NULL];
    [file closeAndReturnError:NULL];
    return data.length == size.unsignedLongLongValue ? data : nil;
}
- (void)picker:(PHPickerViewController *)picker didFinishPicking:(NSArray<PHPickerResult *> *)results {
    [picker dismissViewControllerAnimated:YES completion:nil];
    NSItemProvider *provider = results.firstObject.itemProvider;
    if (!provider) { [self finish:nil kind:0]; return; }
    [provider loadFileRepresentationForTypeIdentifier:UTTypeImage.identifier completionHandler:^(NSURL *url, NSError *error) {
        NSData *data = error ? nil : [self readCopy:url];
        dispatch_async(dispatch_get_main_queue(), ^{ [self finish:data kind:2]; });
    }];
}
- (void)documentPicker:(UIDocumentPickerViewController *)picker didPickDocumentsAtURLs:(NSArray<NSURL *> *)urls {
    NSURL *url = urls.firstObject;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        NSData *data = [self readCopy:url];
        UTType *type = [UTType typeWithFilenameExtension:url.pathExtension];
        int kind = [type conformsToType:UTTypeImage] ? 2 : 1;
        dispatch_async(dispatch_get_main_queue(), ^{ [self finish:data kind:kind]; });
    });
}
@end

void e_paste_image(void *context, ImportResult result) {
    UIPasteboard *board = UIPasteboard.generalPasteboard;
    for (UTType *type in @[UTTypePNG, UTTypeJPEG, UTTypeGIF]) {
        NSData *data = [board dataForPasteboardType:type.identifier];
        if (data) {
            result(context, data.bytes, data.length, 2);
            return;
        }
    }
    result(context, NULL, 0, 2);
}

void e_pick_file(void *context, size_t limit, bool photo, ImportResult result) {
    UIViewController *root = nil;
    for (UIScene *scene in UIApplication.sharedApplication.connectedScenes) {
        if (scene.activationState == UISceneActivationStateForegroundActive && [scene isKindOfClass:UIWindowScene.class]) {
            root = ((UIWindowScene *)scene).keyWindow.rootViewController;
            if (root) break;
        }
    }
    if (active || !root || root.presentedViewController) {
        result(context, NULL, 0, 1);
        return;
    }
    active = [EImport new];
    active.context = context;
    active.limit = limit;
    active.result = result;
    UIViewController *picker;
    if (photo) {
        PHPickerConfiguration *config = [PHPickerConfiguration new];
        config.filter = PHPickerFilter.imagesFilter;
        config.preferredAssetRepresentationMode = PHPickerConfigurationAssetRepresentationModeCompatible;
        PHPickerViewController *photos = [[PHPickerViewController alloc] initWithConfiguration:config];
        photos.delegate = active;
        picker = photos;
    } else {
        UIDocumentPickerViewController *files = [[UIDocumentPickerViewController alloc] initForOpeningContentTypes:@[UTTypeData] asCopy:YES];
        files.delegate = active;
        picker = files;
    }
    [root presentViewController:picker animated:YES completion:nil];
    picker.presentationController.delegate = active;
}
